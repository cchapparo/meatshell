//! Incremental decoding of the private shell-history OSC. SSH reads are not messages.
#[derive(Default)]
pub(super) struct CommandCapture {
    pending: String,
    dropping: bool,
}

impl CommandCapture {
    const PREFIX: &'static str = "\x1b]697;";
    const LIMIT: usize = 1 << 20;

    pub(super) fn feed(&mut self, text: &str) -> (String, Vec<String>) {
        self.pending.push_str(text);
        let mut clean = String::new();
        let mut commands = Vec::new();
        let mut pos = 0;
        loop {
            if self.dropping {
                if let Some((end, len)) = terminator(&self.pending[pos..]) {
                    pos += end + len;
                    self.dropping = false;
                } else {
                    // Preserve a split ST terminator without retaining the payload.
                    let escape = self.pending.ends_with('\x1b');
                    self.pending.clear();
                    if escape {
                        self.pending.push('\x1b');
                    }
                    return (clean, commands);
                }
            }
            let Some(relative) = self.pending[pos..].find('\x1b') else {
                clean.push_str(&self.pending[pos..]);
                self.pending.clear();
                return (clean, commands);
            };
            let start = pos + relative;
            clean.push_str(&self.pending[pos..start]);
            let tail = &self.pending[start..];
            if tail.starts_with(Self::PREFIX) {
                let payload = start + Self::PREFIX.len();
                if let Some((end, len)) = terminator(&self.pending[payload..]) {
                    if end <= Self::LIMIT {
                        let command = self.pending[payload..payload + end].trim();
                        if !command.is_empty() && !command.contains("__ms7") {
                            commands.push(command.to_string());
                        }
                    }
                    pos = payload + end + len;
                } else {
                    if self.pending.len() - payload > Self::LIMIT {
                        self.dropping = true;
                        let escape = self.pending.ends_with('\x1b');
                        self.pending.clear();
                        if escape {
                            self.pending.push('\x1b');
                        }
                    } else {
                        self.pending.drain(..start);
                    }
                    return (clean, commands);
                }
            } else if Self::PREFIX.starts_with(tail) {
                self.pending.drain(..start);
                return (clean, commands);
            } else {
                clean.push('\x1b');
                pos = start + 1;
            }
        }
    }
}

fn terminator(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().find_map(|(i, b)| {
        if *b == 7 {
            Some((i, 1))
        } else if *b == 27 && bytes.get(i + 1) == Some(&b'\\') {
            Some((i, 2))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn bash_prompt_captures_the_first_command_without_waiting_for_the_next_one() {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows: 24,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/bash");
        command.args(["--noprofile", "--norc", "-i"]);
        command.env("PS1", "__MS_PROMPT__ ");
        command.env("HISTFILE", "/dev/null");
        command.env("HISTSIZE", "1000");
        command.env("HISTCONTROL", "ignorespace");
        command.env("HISTTIMEFORMAT", "%F %T ");
        let mut child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let (sender, receiver) = mpsc::channel();
        let pump = std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || sender.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut buffered = Vec::<u8>::new();
        let mut until = |needle: &[u8]| -> Result<Vec<u8>, String> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            loop {
                if let Some(pos) = buffered.windows(needle.len()).position(|v| v == needle) {
                    return Ok(buffered.drain(..pos + needle.len()).collect());
                }
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                let chunk = receiver
                    .recv_timeout(remaining)
                    .map_err(|_| "shell prompt timed out".to_string())?;
                buffered.extend(chunk);
            }
        };
        let result = (|| -> Result<(), String> {
            until(b"__MS_PROMPT__ ")?;
            writer
                .write_all(
                    format!(" {}\r", super::super::PromptShell::Bash.setup_body()).as_bytes(),
                )
                .map_err(|e| e.to_string())?;
            until(b"\x1b]699;ready\x07")?;
            until(b"__MS_PROMPT__ ")?;
            for command in ["echo __FIRST_HISTORY__", "echo 12\\* word"] {
                writer
                    .write_all(format!("{command}\r").as_bytes())
                    .map_err(|e| e.to_string())?;
                let output = until(b"__MS_PROMPT__ ")?;
                let (_, commands) =
                    CommandCapture::default().feed(&String::from_utf8_lossy(&output));
                if !commands.iter().any(|c| c == command) {
                    return Err(
                        "the executed command was not captured before the next prompt".into(),
                    );
                }
            }
            Ok(())
        })();
        let _ = child.kill();
        let _ = child.wait();
        drop(writer);
        drop(pair.master);
        let _ = pump.join();
        result.unwrap();
    }

    #[test]
    fn shell_probe_finds_a_split_marker_after_a_long_login_banner() {
        use super::super::{feed_prompt_probe, PromptShell};
        let banner = "登录提示".repeat(1_000);
        let marker = b"__MEATSHELL_SHELL__:bash";
        for split in 0..marker.len() {
            let mut pending = String::new();
            assert_eq!(feed_prompt_probe(&mut pending, banner.as_bytes()), None);
            assert!(pending.len() < marker.len() + 1);
            assert_eq!(feed_prompt_probe(&mut pending, &marker[..split]), None);
            assert_eq!(
                feed_prompt_probe(&mut pending, &marker[split..]),
                Some(Some(PromptShell::Bash))
            );
        }
    }

    #[test]
    fn each_shell_setup_fits_the_macos_canonical_tty_line() {
        use super::super::{PromptShell, PROMPT_SETUP_PREFIX};
        for shell in [PromptShell::Bash, PromptShell::Zsh] {
            let body = shell.setup_body();
            assert!(body.len() + 2 < 1024, "{shell:?} setup would be truncated");
            assert!(body.starts_with(PROMPT_SETUP_PREFIX));
            assert!(body.contains("697;%s"));
            assert!(body.contains("699;ready"));
        }
    }

    #[test]
    fn initialization_resumes_after_login_answers_and_waits_during_editing() {
        use super::super::{classify_pre_setup_input, ready_for_prompt_setup, PreSetupInput::*};
        for input in [b"y".as_slice(), b"\x1b[A", b"\x1bOD", &[0x7f]] {
            assert_eq!(classify_pre_setup_input(input), Editing);
        }
        for input in [b"\r".as_slice(), b"y\r", &[3], &[4]] {
            assert_eq!(classify_pre_setup_input(input), Submitted);
        }
        for input in [b"\x1b[24;80R".as_slice(), b"\x1b[I", b"\x1b[?62;22c"] {
            assert_eq!(classify_pre_setup_input(input), TerminalReply);
        }
        for prompt in [
            "Password:",
            "Activate environment (y/n)",
            "Work directory [Y/n]",
            "Proceed yes/no",
        ] {
            assert!(!ready_for_prompt_setup(prompt));
        }
        assert!(ready_for_prompt_setup("root@demo:~# "));
    }

    #[test]
    fn captures_every_utf8_boundary_and_split_st_without_losing_visible_output() {
        for ending in ["\x07", "\x1b\\"] {
            let input = format!("before\x1b]697;echo 中文{ending}after");
            for cut in (0..=input.len()).filter(|i| input.is_char_boundary(*i)) {
                let mut parser = CommandCapture::default();
                let (a, mut commands) = parser.feed(&input[..cut]);
                let (b, more) = parser.feed(&input[cut..]);
                commands.extend(more);
                assert_eq!(a + &b, "beforeafter", "split {cut}");
                assert_eq!(commands, vec!["echo 中文"], "split {cut}");
            }
        }
    }

    #[test]
    fn preserves_other_controls_and_handles_adjacent_commands() {
        let input = "\x1b[31mred\x1b[0m\x1b]7;file:///root\x07\x1b]697;one\x07\x1b]697;two\x1b\\$ ";
        let mut parser = CommandCapture::default();
        let mut clean = String::new();
        let mut commands = Vec::new();
        for byte in input.as_bytes() {
            let (output, more) =
                parser.feed(std::str::from_utf8(std::slice::from_ref(byte)).unwrap());
            clean.push_str(&output);
            commands.extend(more);
        }
        assert_eq!(clean, "\x1b[31mred\x1b[0m\x1b]7;file:///root\x07$ ");
        assert_eq!(commands, vec!["one", "two"]);
    }

    #[test]
    fn bounds_unterminated_payload_and_recovers_after_a_split_terminator() {
        let mut parser = CommandCapture::default();
        parser.feed(&format!(
            "\x1b]697;{}",
            "x".repeat(CommandCapture::LIMIT + 1)
        ));
        assert!(parser.pending.len() <= 1);
        assert!(parser.feed("more\x1b").0.is_empty());
        assert_eq!(
            parser.feed("\\ok\x1b]697;real\x07"),
            ("ok".into(), vec!["real".into()])
        );
    }
}

#[cfg(test)]
mod probe_tests {
    use super::super::{remote_supports_prompt_setup, PromptShell, PROMPT_SHELL_PROBE};
    use async_trait::async_trait;
    use russh::{client, server, Channel, ChannelId, CryptoVec};
    use ssh_key::{PrivateKey, PublicKey};
    use std::{sync::Arc, time::Duration};

    struct ProbeServer;
    #[async_trait]
    impl server::Handler for ProbeServer {
        type Error = russh::Error;

        async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
            Ok(server::Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            _: &mut server::Session,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }

        async fn exec_request(
            &mut self,
            id: ChannelId,
            command: &[u8],
            session: &mut server::Session,
        ) -> Result<(), Self::Error> {
            assert_eq!(command, PROMPT_SHELL_PROBE);
            session.channel_success(id)?;
            session.data(id, vec![b'x'; 1024].into())?;
            let handle = session.handle();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(1100)).await;
                handle
                    .data(id, CryptoVec::from_slice(b"\n__MEATSHELL_SHELL__:bash\n"))
                    .await
                    .unwrap();
                // Intentionally omit CHANNEL_CLOSE: a valid result must survive
                // the client's bounded wait for the probe channel to drain.
            });
            Ok(())
        }
    }

    struct ProbeClient(PublicKey);
    #[async_trait]
    impl client::Handler for ProbeClient {
        type Error = russh::Error;
        async fn check_server_key(&mut self, key: &PublicKey) -> Result<bool, Self::Error> {
            Ok(key == &self.0)
        }
    }

    #[tokio::test]
    async fn ssh_probe_keeps_a_delayed_shell_marker_even_without_a_prompt_channel_close() {
        let key = PrivateKey::random(&mut rand::rngs::OsRng, ssh_key::Algorithm::Ed25519).unwrap();
        let client = ProbeClient(key.public_key().clone());
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let (client_io, server_io) = tokio::io::duplex(65536);
        let server_task = tokio::spawn(async move {
            server::run_stream(config, server_io, ProbeServer)
                .await
                .unwrap()
                .await
        });
        let mut handle =
            client::connect_stream(Arc::new(client::Config::default()), client_io, client)
                .await
                .unwrap();
        assert!(handle.authenticate_none("test").await.unwrap());
        assert_eq!(
            remote_supports_prompt_setup(&handle).await,
            Some(PromptShell::Bash)
        );
        drop(handle);
        server_task.abort();
    }
}
