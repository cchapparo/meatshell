use super::*;

struct PasswordServer;
#[async_trait]
impl russh::server::Handler for PasswordServer {
    type Error = anyhow::Error;
    async fn auth_password(&mut self, user: &str, password: &str) -> Result<russh::server::Auth> {
        Ok(if user == "root" && password == "correct" {
            russh::server::Auth::Accept
        } else {
            russh::server::Auth::Reject {
                proceed_with_methods: None,
            }
        })
    }
}

// Run in a child with its own profile, never writing known_hosts in real config.
#[test]
fn password_retry_round_trip() {
    if std::env::var_os("MEATSHELL_AUTH_RETRY_CHILD").is_none() {
        let dir =
            std::env::temp_dir().join(format!("meatshell-auth-retry-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "password_retry_round_trip",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("MEATSHELL_AUTH_RETRY_CHILD", "1")
            .env("MEATSHELL_DATA_DIR", &dir)
            .output()
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    crate::config::configure_profile(&mut vec![]).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let config = Arc::new(russh::server::Config {
                auth_rejection_time: std::time::Duration::ZERO,
                auth_rejection_time_initial: Some(std::time::Duration::ZERO),
                keys: vec![
                    PrivateKey::random(&mut rand::rngs::OsRng, ssh_key::Algorithm::Ed25519)
                        .unwrap(),
                ],
                ..Default::default()
            });
            let server = tokio::spawn(async move {
                let mut connections = tokio::task::JoinSet::new();
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let config = config.clone();
                    connections.spawn(async move {
                        if let Ok(session) =
                            russh::server::run_stream(config, stream, PasswordServer).await
                        {
                            let _ = session.await;
                        }
                    });
                }
            });
            // Saved wrong password, missing password then wrong input, and cancel.
            for (saved, replies, expected_prompts, cancelled) in [
                (
                    "wrong",
                    vec![Some("still-wrong"), Some("correct")],
                    2,
                    false,
                ),
                ("", vec![Some("wrong"), Some("correct")], 2, false),
                ("wrong", vec![None], 1, true),
            ] {
                let mut session = Session::new_empty();
                session.host = "127.0.0.1".into();
                session.port = port;
                session.password = Secret::new(saved);
                let (events, mut rx) = mpsc::unbounded_channel();
                let ui = tokio::spawn(async move {
                    let mut replies = replies.into_iter();
                    let mut count = 0;
                    while let Some(event) = rx.recv().await {
                        match event {
                            SessionEvent::HostKeyPrompt { responder, .. } => {
                                responder.respond(true)
                            }
                            SessionEvent::CredentialPrompt {
                                rejected_password,
                                responder,
                                ..
                            } => {
                                if count > 0 || !saved.is_empty() {
                                    assert!(rejected_password.is_some());
                                }
                                count += 1;
                                let reply = replies.next().expect("unexpected extra prompt");
                                responder.respond(reply.map(|p| ("root".into(), p.into(), false)));
                            }
                            SessionEvent::Closed(_) => {
                                panic!("auth retry must not close the UI session")
                            }
                            _ => {}
                        }
                    }
                    count
                });
                let config = ssh_client_config();
                let (mut h, mut jumps, mut forwards) =
                    connect_ssh(&session, &[], config.clone(), &events)
                        .await
                        .unwrap();
                let result = authenticate_session(
                    &mut h,
                    &mut jumps,
                    &mut forwards,
                    &session,
                    &[],
                    config,
                    &events,
                )
                .await
                .unwrap();
                assert!(if cancelled {
                    matches!(result, AuthResult::Cancelled)
                } else {
                    matches!(result, AuthResult::Success)
                });
                disconnect_ssh(&h, "test finished").await;
                drop(h);
                drop(events);
                assert_eq!(ui.await.unwrap(), expected_prompts);
            }
            server.abort();
        })
        .await
        .expect("password retry must not hang");
    });
}
