use super::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, PointerEventButton, WindowEvent};

struct Backend(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);
impl slint::platform::Platform for Backend {
    fn create_window_adapter(
        &self,
    ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}

fn settle(window: &MinimalSoftwareWindow) {
    for _ in 0..2 {
        slint::platform::update_timers_and_animations();
        let mut pixels = vec![slint::Rgb8Pixel::default(); 1000 * 850];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut pixels, 1000);
        });
    }
    slint::platform::update_timers_and_animations();
}

fn key(window: &MinimalSoftwareWindow, text: impl Into<SharedString>) {
    let text = text.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

fn host() -> (
    AppWindow,
    Rc<MinimalSoftwareWindow>,
    Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>,
) {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Backend(windows.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    let window = windows.borrow()[0].clone();
    window.set_size(slint::PhysicalSize::new(1000, 850));
    settle(&window);
    (ui, window, windows)
}

fn bind_cancellations(ui: &AppWindow, calls: Rc<RefCell<Vec<&'static str>>>, window_id: u64) {
    let weak = ui.as_weak();
    let count = calls.clone();
    ui.on_session_dialog_cancel(move || {
        count.borrow_mut().push("session");
        weak.upgrade().unwrap().set_dialog_open(false);
    });
    let weak = ui.as_weak();
    let count = calls.clone();
    ui.on_cred_reject(move || {
        count.borrow_mut().push("credentials");
        resolve_front_cred(&weak.upgrade().unwrap(), window_id, false);
    });
    let weak = ui.as_weak();
    let count = calls.clone();
    ui.on_mfa_cancel(move || {
        count.borrow_mut().push("mfa");
        resolve_front_mfa(&weak.upgrade().unwrap(), window_id, false);
    });
    let weak = ui.as_weak();
    let count = calls.clone();
    ui.on_hostkey_reject(move || {
        count.borrow_mut().push("host-key");
        resolve_front_hostkey(&weak.upgrade().unwrap(), window_id, false);
    });
    ui.on_paste_confirm_cancelled(move || {
        calls.borrow_mut().push("paste");
    });
}

#[test]
fn every_app_modal_cancels_after_keyboard_navigation() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        let calls = Rc::new(RefCell::new(Vec::new()));
        bind_cancellations(&ui, calls.clone(), 10);
        type Case = (&'static str, fn(&AppWindow, bool), fn(&AppWindow) -> bool);
        let cases: &[Case] = &[
            (
                "shortcuts",
                AppWindow::set_shortcuts_open,
                AppWindow::get_shortcuts_open,
            ),
            (
                "about",
                AppWindow::set_about_open,
                AppWindow::get_about_open,
            ),
            (
                "settings",
                AppWindow::set_interface_open,
                AppWindow::get_interface_open,
            ),
            (
                "session",
                AppWindow::set_dialog_open,
                AppWindow::get_dialog_open,
            ),
            (
                "group",
                AppWindow::set_group_dialog_open,
                AppWindow::get_group_dialog_open,
            ),
            (
                "rename",
                AppWindow::set_tab_rename_open,
                AppWindow::get_tab_rename_open,
            ),
            (
                "commands",
                AppWindow::set_quick_cmd_manage_open,
                AppWindow::get_quick_cmd_manage_open,
            ),
            (
                "command-group",
                AppWindow::set_qcg_open,
                AppWindow::get_qcg_open,
            ),
            (
                "sftp",
                AppWindow::set_sftp_prompt_open,
                AppWindow::get_sftp_prompt_open,
            ),
            (
                "permissions",
                AppWindow::set_chmod_open,
                AppWindow::get_chmod_open,
            ),
            (
                "import",
                AppWindow::set_batch_import_open,
                AppWindow::get_batch_import_open,
            ),
            (
                "delete",
                AppWindow::set_confirm_delete_open,
                AppWindow::get_confirm_delete_open,
            ),
            (
                "paste",
                AppWindow::set_paste_confirm_open,
                AppWindow::get_paste_confirm_open,
            ),
            (
                "host-key",
                AppWindow::set_hostkey_prompt_open,
                AppWindow::get_hostkey_prompt_open,
            ),
            (
                "credentials",
                AppWindow::set_cred_prompt_open,
                AppWindow::get_cred_prompt_open,
            ),
            (
                "mfa",
                AppWindow::set_mfa_prompt_open,
                AppWindow::get_mfa_prompt_open,
            ),
            (
                "exit",
                AppWindow::set_confirm_close_open,
                AppWindow::get_confirm_close_open,
            ),
        ];
        for (name, open, is_open) in cases {
            open(&ui, true);
            settle(&window);
            assert!(ui.get_modal_open(), "{name} must own the modal layer");
            for _ in 0..32 {
                key(&window, Key::Tab);
            }
            key(&window, Key::Escape);
            settle(&window);
            assert!(
                !is_open(&ui),
                "{name}: Escape was lost after Tab navigation"
            );
            assert!(!ui.get_modal_open());
            ui.set_is_mac(true);
            open(&ui, true);
            settle(&window);
            for _ in 0..32 {
                key(&window, Key::Backtab);
            }
            let command = if cfg!(target_os = "macos") {
                Key::Meta
            } else {
                Key::Control
            };
            window.dispatch_event(WindowEvent::KeyPressed {
                text: command.into(),
            });
            key(&window, ".");
            window.dispatch_event(WindowEvent::KeyReleased {
                text: command.into(),
            });
            ui.set_is_mac(false);
            settle(&window);
            assert!(
                !is_open(&ui),
                "{name}: reverse navigation escaped the modal"
            );
        }
        for expected in ["session", "host-key", "credentials", "mfa", "paste"] {
            assert_eq!(calls.borrow().iter().filter(|&&s| s == expected).count(), 2);
        }
    })
    .join()
    .unwrap();
}

#[test]
fn top_layer_keeps_underlying_draft_and_uses_business_cancellation() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        let calls = Rc::new(RefCell::new(Vec::new()));
        bind_cancellations(&ui, calls.clone(), 20);
        ui.set_dialog_open(true);
        ui.set_dialog_password("unsaved-fixture".into());
        settle(&window);
        ui.set_cred_password("typed-fixture".into());
        ui.set_cred_prompt_open(true);
        settle(&window);
        key(&window, Key::Escape);
        settle(&window);
        assert!(!ui.get_cred_prompt_open());
        assert!(ui.get_cred_password().is_empty());
        assert!(ui.get_dialog_open());
        assert_eq!(ui.get_dialog_password(), "unsaved-fixture");
        assert_eq!(&*calls.borrow(), &["credentials"]);
        ui.set_confirm_close_open(true);
        settle(&window);
        key(&window, Key::Escape);
        settle(&window);
        assert!(!ui.get_confirm_close_open());
        assert!(ui.get_dialog_open());
        key(&window, Key::Escape);
        settle(&window);
        assert!(!ui.get_dialog_open());
        assert!(ui.get_dialog_password().is_empty());
        assert_eq!(&*calls.borrow(), &["credentials", "session"]);
    })
    .join()
    .unwrap();
}

#[test]
fn confirmation_and_backdrop_policies_are_explicit() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        let confirms = Rc::new(Cell::new(0));
        let count = confirms.clone();
        ui.on_paste_confirmed(move |_| count.set(count.get() + 1));
        ui.set_confirm_delete_open(true);
        settle(&window);
        key(&window, Key::Return);
        assert!(
            ui.get_confirm_delete_open(),
            "destructive Enter must remain opt-in"
        );
        key(&window, Key::Escape);
        settle(&window);
        ui.set_paste_confirm_open(true);
        settle(&window);
        let pos = slint::LogicalPosition::new(8., 8.);
        window.dispatch_event(WindowEvent::PointerPressed {
            position: pos,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: pos,
            button: PointerEventButton::Left,
        });
        assert!(
            ui.get_paste_confirm_open(),
            "protected backdrop must not cancel paste"
        );
        key(&window, Key::Return);
        settle(&window);
        assert!(!ui.get_paste_confirm_open());
        assert_eq!(confirms.get(), 1);
    })
    .join()
    .unwrap();
}

#[test]
fn modal_keyboard_state_is_local_to_each_window() {
    std::thread::spawn(|| {
        let (first, first_window, windows) = host();
        let second = AppWindow::new().unwrap();
        second.show().unwrap();
        let second_window = windows.borrow()[1].clone();
        second_window.set_size(slint::PhysicalSize::new(1000, 850));
        first.set_shortcuts_open(true);
        second.set_about_open(true);
        settle(&first_window);
        settle(&second_window);
        key(&second_window, Key::Escape);
        settle(&second_window);
        assert!(!second.get_about_open());
        assert!(first.get_shortcuts_open());
        key(&first_window, Key::Escape);
        settle(&first_window);
        assert!(!first.get_shortcuts_open());
    })
    .join()
    .unwrap();
}

#[test]
fn detached_windows_share_cancel_keys_and_editor_guards_unsaved_changes() {
    std::thread::spawn(|| {
        let (_main, _, windows) = host();
        let process_ui = ProcWindow::new().unwrap();
        process_ui.show().unwrap();
        let process_window = windows.borrow()[1].clone();
        process_window.set_size(slint::PhysicalSize::new(1000, 850));
        let closes = Rc::new(Cell::new(0));
        let count = closes.clone();
        process_ui.on_close_window(move || count.set(count.get() + 1));
        settle(&process_window);
        key(&process_window, Key::Escape);
        assert_eq!(closes.get(), 1);

        let system_ui = SystemInfoWindow::new().unwrap();
        system_ui.show().unwrap();
        let system_window = windows.borrow()[2].clone();
        system_window.set_size(slint::PhysicalSize::new(1000, 850));
        let count = closes.clone();
        system_ui.on_close_window(move || count.set(count.get() + 1));
        settle(&system_window);
        key(&system_window, Key::Escape);
        assert_eq!(closes.get(), 2);

        let editor = EditorWindow::new().unwrap();
        editor.set_editor_open(true);
        editor.show().unwrap();
        let editor_window = windows.borrow()[3].clone();
        editor_window.set_size(slint::PhysicalSize::new(1000, 850));
        let count = closes.clone();
        editor.on_close_editor(move || count.set(count.get() + 1));
        settle(&editor_window);
        key(&editor_window, "x");
        assert_eq!(
            editor.get_editor_content(),
            "x",
            "editor must restore input focus"
        );
        assert!(editor.get_editor_dirty());
        key(&editor_window, Key::Escape);
        settle(&editor_window);
        assert!(editor.get_discard_confirm_open());
        assert_eq!(closes.get(), 2);
        key(&editor_window, Key::Return);
        assert!(
            editor.get_discard_confirm_open(),
            "Enter must not discard changes"
        );
        key(&editor_window, Key::Escape);
        settle(&editor_window);
        assert!(!editor.get_discard_confirm_open());
        assert_eq!(editor.get_editor_content(), "x");
        editor.set_editor_dirty(false);
        key(&editor_window, Key::Escape);
        assert_eq!(closes.get(), 3);
    })
    .join()
    .unwrap();
}

fn wire_fixture_sessions(
    ui: &AppWindow,
    store: Rc<RefCell<ConfigStore>>,
    sessions: Rc<VecModel<SessionInfo>>,
) -> Rc<WindowRegistry<slint::Weak<AppWindow>>> {
    let registry = Rc::new(WindowRegistry::default());
    let owner = ui.as_weak();
    let config = store.clone();
    let model = sessions.clone();
    registry.add_config_listener(
        99,
        Rc::new(move || {
            super::session_callbacks::sync_sessions_for_window(&owner, &config.borrow(), &model);
            if let Some(window) = owner.upgrade() {
                window.invoke_refresh_quick_connect();
                window.invoke_refresh_recent_sessions();
            }
        }),
    );
    wire_session_callbacks(
        ui,
        99,
        store,
        registry.clone(),
        sessions,
        Default::default(),
        Default::default(),
        Rc::new(RefCell::new(crate::layout::Layout::new(vec![], "".into()))),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Arc::new(Runtime::new().unwrap()),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Rc::new(EditorWindow::new().unwrap()),
    );
    registry
}

// Coordinates below are measured with the Windows UI font in a fixed-size fixture.
#[cfg(windows)]
#[test]
fn saved_secret_reveal_flows_through_the_real_app_window() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        window.set_size(slint::PhysicalSize::new(1000, 1100));
        ui.set_ui_font_family("Microsoft YaHei".into());
        let mut saved = Session::new_empty();
        saved.id = "reveal-fixture".into();
        saved.host = "example.invalid".into();
        saved.password = Secret::new("fixture-only-password");
        let dir = std::env::temp_dir().join(format!("ms-reveal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            dir.join("sessions.json"),
            vec![saved.clone()],
        )));
        let mut outer = Session::new_empty();
        outer.id = "a".into();
        outer.host = "a.invalid".into();
        let mut inner = Session::new_empty();
        inner.id = "b".into();
        inner.host = "b.invalid".into();
        inner.jump_session_id = "a".into();
        store.borrow_mut().cache.sessions.extend([outer, inner]);
        store.borrow_mut().cache.sessions[0].jump_session_id = "b".into();
        wire_fixture_sessions(&ui, store.clone(), Default::default());
        ui.invoke_edit_session(saved.id.clone().into());
        let render = || {
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![slint::Rgb8Pixel::default(); 1000 * 1100];
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut pixels, 1000);
            });
            slint::platform::update_timers_and_animations();
            pixels
        };
        let pixels = render();
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        image::save_buffer(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/reveal-before.png"),
            &bytes,
            1000,
            1100,
            image::ColorType::Rgb8,
        )
        .unwrap();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            window.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
            render();
        };
        let password_pixels = |pixels: &[slint::Rgb8Pixel]| {
            (568..628)
                .flat_map(|y| {
                    (312..650).map(move |x| {
                        let p = pixels[y * 1000 + x];
                        (p.r, p.g, p.b)
                    })
                })
                .collect::<Vec<_>>()
        };
        // The MCP-access row (#432) grows the centered dialog by 30px:
        // content above it sits 15px higher and the footer 15px lower. The
        // pinned action footer (#525) adds 13px more: content sits a further
        // ~7px higher and the Save button ~14px lower.
        click(308., 646.);
        assert!(ui.get_dialog_allow_secret_reveal());
        assert_eq!(
            ui.get_dialog_password(),
            "fixture-only-password",
            "opt-in must load the saved value masked"
        );
        // Save without opening the eye: the permission must persist independently.
        click(660., 1029.);
        assert!(
            !ui.get_dialog_open(),
            "save failed: {}",
            ui.get_dialog_test_status()
        );
        assert!(ui.get_dialog_password().is_empty());
        let raw = std::fs::read_to_string(dir.join("sessions.json")).unwrap();
        let disk: crate::config::ConfigFile = serde_json::from_str(&raw).unwrap();
        assert!(
            disk.sessions
                .iter()
                .find(|s| s.id == saved.id)
                .unwrap()
                .allow_secret_reveal
        );
        assert!(!raw.contains("fixture-only-password"));
        ui.invoke_edit_session(saved.id.clone().into());
        let masked = password_pixels(&render());
        assert_eq!(ui.get_dialog_password(), "fixture-only-password");
        click(680., 598.);
        assert!(
            masked != password_pixels(&render()),
            "eye must visibly switch from dots to the saved text"
        );
        click(680., 598.);
        assert!(
            masked == password_pixels(&render()),
            "second click must hide the value again"
        );
        // Type a replacement through the real TextInput, then save and reopen.
        click(400., 598.);
        let control = if cfg!(target_os = "macos") {
            Key::Meta
        } else {
            Key::Control
        };
        window.dispatch_event(WindowEvent::KeyPressed {
            text: control.into(),
        });
        key(&window, "a");
        window.dispatch_event(WindowEvent::KeyReleased {
            text: control.into(),
        });
        for ch in "fixture-new-password".chars() {
            key(&window, ch.to_string());
        }
        assert_eq!(ui.get_dialog_password(), "fixture-new-password");
        ui.set_dialog_allow_secret_reveal(false);
        render();
        ui.set_dialog_allow_secret_reveal(true);
        render();
        assert_eq!(
            ui.get_dialog_password(),
            "fixture-new-password",
            "toggling opt-in must not overwrite a typed replacement"
        );
        click(660., 1029.);
        assert!(!ui.get_dialog_open(), "replacement save failed");
        ui.invoke_edit_session(saved.id.clone().into());
        let masked_new = password_pixels(&render());
        assert!(ui.get_dialog_allow_secret_reveal());
        assert_eq!(ui.get_dialog_password(), "fixture-new-password");
        click(680., 598.);
        assert!(masked_new != password_pixels(&render()));
        ui.set_dialog_allow_secret_reveal(false);
        render();
        click(660., 1011.);
        assert!(!ui.get_dialog_open(), "opt-out save failed");
        ui.invoke_edit_session(saved.id.clone().into());
        render();
        assert!(!ui.get_dialog_allow_secret_reveal());
        assert!(ui.get_dialog_password().is_empty());
        assert!(ui.invoke_reveal_session_secret(false).is_empty());
        ui.invoke_session_dialog_cancel();
        render();
        assert!(ui.get_dialog_password().is_empty());
        let mut key_session = Session::new_empty();
        key_session.id = "key-fixture".into();
        key_session.host = "key.invalid".into();
        key_session.auth = AuthMethod::Key;
        key_session.password = Secret::new("fixture-passphrase");
        key_session.private_key_inline = Secret::new("fixture-inline-key");
        key_session.allow_secret_reveal = true;
        store.borrow_mut().upsert(key_session);
        store.borrow().save().unwrap();
        ui.invoke_edit_session("key-fixture".into());
        render();
        assert_eq!(ui.get_dialog_password(), "fixture-passphrase");
        assert_eq!(ui.get_dialog_key_inline(), "fixture-inline-key");
        ui.invoke_session_dialog_cancel();
        render();
        assert!(ui.get_dialog_key_inline().is_empty());
        let raw = std::fs::read_to_string(dir.join("sessions.json")).unwrap();
        assert!(!raw.contains("fixture-new-password") && !raw.contains("fixture-inline-key"));
        // Verify the newly typed value actually reached disk, not only the UI cache.
        use base64::Engine as _;
        use chacha20poly1305::{
            aead::{Aead, KeyInit},
            ChaCha20Poly1305, Nonce,
        };
        let disk: crate::config::ConfigFile = serde_json::from_str(&raw).unwrap();
        let password = &disk
            .sessions
            .iter()
            .find(|s| s.id == saved.id)
            .unwrap()
            .password;
        let encrypted = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(password.as_str().strip_prefix("enc:v1:").unwrap())
            .unwrap();
        let cipher = ChaCha20Poly1305::new_from_slice(&store.borrow().key).unwrap();
        let decrypted = cipher
            .decrypt(Nonce::from_slice(&encrypted[..12]), &encrypted[12..])
            .unwrap();
        assert_eq!(decrypted, b"fixture-new-password");
        let _ = std::fs::remove_dir_all(dir);
    })
    .join()
    .unwrap();
}

#[test]
fn quick_command_manage_menu_highlights_the_hovered_action() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        ui.set_dark_mode(false);
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            std::env::temp_dir().join(format!("quick-manager-delete-{}.json", uuid::Uuid::new_v4())),
            vec![],
        )));
        let command = crate::config::QuickCommand {
            name: "Sample".into(),
            command: "echo sample".into(),
            group: "default".into(),
            send_enter: true,
        };
        store.borrow_mut().set_quick_commands(vec![command.clone()]);
        quick_commands::wire_delete_confirmation(&ui, store.clone());
        let deleted = Rc::new(Cell::new(-1));
        let calls = deleted.clone();
        ui.on_delete_quick_command(move |index| calls.set(index));
        ui.set_quick_commands(ModelRc::new(VecModel::from(vec![crate::ui::QuickCmd {
            name: "Sample".into(),
            command: "echo sample".into(),
            command_preview: "echo sample".into(),
            group: "default".into(),
            orig_index: 0,
            ..Default::default()
        }])));
        ui.set_quick_cmd_manage_open(true);
        let render = || {
            settle(&window);
            let mut pixels = vec![slint::Rgb8Pixel::default(); 1000 * 850];
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 1000);
            });
            pixels
        };
        let page = render();
        let x = 440;
        // The command card has a 38px background distinct from the white panel.
        // Locate it by its fill because font metrics change its y coordinate.
        let y = (470..660)
            .find(|&y| {
                (y..y + 34).all(|row| {
                    let pixel = page[row * 1000 + x];
                    [pixel.r, pixel.g, pixel.b] == [245, 245, 247]
                })
            })
            .expect("command card") + 12;
        let position = slint::LogicalPosition::new(x as f32, y as f32);
        let button = PointerEventButton::Right;
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        let idle = render();
        let hover = |offset| {
            window.dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(x as f32 + 100., (y + offset) as f32),
            });
            render()
        };
        let edit_pixel = (y + 17) * 1000 + x + 120;
        let delete_pixel = (y + 75) * 1000 + x + 120;
        let edit = hover(17);
        assert!(edit[edit_pixel].b.abs_diff(edit[edit_pixel].r) >= 24);
        assert_eq!(edit[delete_pixel], idle[delete_pixel]);
        let delete = hover(75);
        assert_eq!(delete[edit_pixel], idle[edit_pixel]);
        assert!(delete[delete_pixel].r > delete[delete_pixel].g + 24);

        let position = slint::LogicalPosition::new(x as f32 + 100., (y + 75) as f32);
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        settle(&window);
        assert!(ui.get_quick_command_delete_open());
        assert_eq!(ui.get_quick_command_delete_name(), "Sample");
        assert_eq!(deleted.get(), -1);
        // A different window replaced the record while confirmation was up.
        store.borrow_mut().set_quick_commands(vec![crate::config::QuickCommand {
            name: "Other command".into(),
            ..command
        }]);
        ui.invoke_resolve_quick_command_delete(true);
        assert_eq!(deleted.get(), -1);
        assert!(!ui.get_quick_command_delete_open());
        assert!(ui.get_quick_cmd_manage_open());
    })
    .join()
    .unwrap();
}

#[test]
fn quick_command_editor_drag_resizes_the_field() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        ui.set_lang_en(true);
        ui.set_qcm_edit_index(0);
        ui.set_qcm_name("sample".into());
        ui.set_qcm_command("echo first\necho second".into());
        ui.set_quick_cmd_manage_open(true);
        settle(&window);
        let editor_corner = || {
            let mut pixels = vec![slint::Rgb8Pixel::default(); 1000 * 850];
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut pixels, 1000);
            });
            // Sample the empty center, then find the two edges of the editor.
            // Button label widths and font metrics vary between platforms.
            let pixel = |x: usize, y: usize| pixels[y * 1000 + x];
            let inside = pixel(400, 390);
            let right = (401..1000).find(|&x| pixel(x, 390) != inside).unwrap();
            let bottom = (391..850).find(|&y| pixel(400, y) != inside).unwrap();
            slint::LogicalPosition::new(right as f32 - 6., bottom as f32 - 6.)
        };
        let start = editor_corner();
        let end = slint::LogicalPosition::new(start.x + 45., start.y + 75.);
        window.dispatch_event(WindowEvent::PointerPressed {
            position: start,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerMoved { position: end });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: end,
            button: PointerEventButton::Left,
        });
        settle(&window);
        let corner = editor_corner();
        assert!((corner.x - end.x).abs() <= 1. && (corner.y - end.y).abs() <= 1.);
        assert_eq!(ui.get_qcm_command(), "echo first\necho second");

        // Click Save on the expanded form and check what the callback receives.
        let saved = Rc::new(RefCell::new(None));
        let result = saved.clone();
        ui.on_save_quick_command(move |index, name, command, _, _| {
            *result.borrow_mut() = Some((index, name, command));
        });
        let save =
            slint::LogicalPosition::new(500. + ui.get_qcm_dialog_width() / 2. - 38., start.y - 54.);
        for event in [
            WindowEvent::PointerPressed {
                position: save,
                button: PointerEventButton::Left,
            },
            WindowEvent::PointerReleased {
                position: save,
                button: PointerEventButton::Left,
            },
        ] {
            window.dispatch_event(event);
        }
        assert_eq!(
            *saved.borrow(),
            Some((0, "sample".into(), "echo first\necho second".into()))
        );
    })
    .join()
    .unwrap();
}

#[test]
fn close_to_tray_preference_is_shared_and_persisted() {
    std::thread::spawn(|| {
        let (main, _, _) = host();
        let other = AppWindow::new().unwrap();
        let registry = Rc::new(WindowRegistry::default());
        let path = std::env::temp_dir().join(format!("tray-{}.json", uuid::Uuid::new_v4()));
        let store = Rc::new(RefCell::new(crate::config::fixture_store(path.clone(), vec![])));
        for window in [&main, &other] {
            registry.register(window.as_weak());
            tray::wire_preference(window, store.clone(), registry.clone());
            assert!(window.get_close_to_tray());
            assert!(!tray::should_hide(window)); // No tray on the test backend.
            window.set_tray_available(true);
            assert!(tray::should_hide(window));
        }

        main.invoke_set_close_to_tray(false);
        assert!(!tray::should_hide(&main));
        assert!(!tray::should_hide(&other));
        let disk: crate::config::ConfigFile =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk.close_to_tray, Some(false));

        let later = AppWindow::new().unwrap();
        registry.register(later.as_weak());
        tray::wire_preference(&later, store.clone(), registry.clone());
        assert!(!later.get_close_to_tray());
        other.invoke_set_close_to_tray(true);
        assert!(tray::should_hide(&main));
        assert!(later.get_close_to_tray());
        assert!(!tray::should_hide(&later));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn recent_quick_connect_opens_new_connection_and_lists_saved_history() {
    std::thread::spawn(|| {
        let (ui, surface, _) = host();
        let path = std::env::temp_dir().join(format!("quick-recent-{}.json", uuid::Uuid::new_v4()));
        let session = |name: &str, host: &str, group: &str| Session {
            name: name.into(),
            host: host.into(),
            group: group.into(),
            user: "root".into(),
            ..Session::new_empty()
        };
        let first = session("Web", "192.0.2.18", "JP");
        let second = session("Web", "2001:db8::4", "Lab");
        let unused = session("Spare Web", "203.0.113.8", "Backup");
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![first.clone(), second.clone(), unused.clone()],
        )));
        let registry = wire_fixture_sessions(&ui, store.clone(), Rc::new(VecModel::default()));
        registry.register(ui.as_weak());
        quick_connect::wire_recent(&ui, store.clone(), registry);
        assert_eq!(ui.get_recent_sessions().row_count(), 0);

        ui.set_dock_central_w(1000.);
        ui.set_dock_central_h(800.);
        ui.set_panes(ModelRc::new(VecModel::from(vec![PaneInfo {
            id: 0,
            w: 1000.,
            h: 800.,
            focused: true,
            ..Default::default()
        }])));
        settle(&surface);
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, ui.get_content_origin_y() + y);
            let button = PointerEventButton::Left;
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        // New Connection is available even before the first successful login.
        click(832., 187.);
        assert!(ui.get_dialog_open());
        assert!(!ui.get_dialog_editing());
        assert!(ui.get_dialog_host().is_empty());
        ui.invoke_session_dialog_cancel();
        assert!(!ui.get_dialog_open());

        // The home search works before any login, independently of other filters.
        ui.invoke_host_search_changed("192.0.2.18".into());
        let search = |query: &str| {
            ui.set_recent_session_query(query.into());
            ui.invoke_refresh_recent_sessions();
        };
        search("missing.example.invalid");
        assert!(ui.get_home_search_active());
        assert_eq!(ui.get_recent_sessions().row_count(), 0);
        assert_eq!(ui.get_recent_session_selected(), -1);
        for query in ["  sPaRe  ", "203.0.113", "root@203.0.113.8:22"] {
            search(query);
            assert_eq!(ui.get_recent_sessions().row_count(), 1);
            let row = ui.get_recent_sessions().row_data(0).unwrap();
            assert_eq!(row.id, unused.id.as_str());
            assert_eq!(row.group, "Backup");
        }
        search("   ");
        assert!(!ui.get_home_search_active());
        assert_eq!(ui.get_recent_sessions().row_count(), 0);

        let editor = EditorWindow::new().unwrap();
        ui.set_terminals(ModelRc::new(VecModel::<TerminalState>::default()));
        let statuses = TabStatuses::default();
        for session in [&first, &second] {
            statuses.lock().unwrap().insert(
                session.id.clone(),
                TabStatus {
                    session_id: session.id.clone(),
                    ..Default::default()
                },
            );
            apply_session_event_to_window(
                &ui,
                &editor,
                1,
                &session.id,
                SessionEvent::Connected,
                &Default::default(),
                &Default::default(),
                &statuses,
                &Default::default(),
                &Default::default(),
            );
        }
        let rows: Vec<_> = ui.get_recent_sessions().iter().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, second.id.as_str());
        assert_eq!(rows[0].group, "Lab");
        assert_eq!(rows[1].id, first.id.as_str());
        let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(disk["sessions"][0]["last_used"].is_string());

        search("root@[2001:0db8::4]:22");
        assert_eq!(ui.get_recent_sessions().row_count(), 1);
        assert_eq!(
            ui.get_recent_sessions().row_data(0).unwrap().id,
            second.id.as_str()
        );
        search("web");
        let matches: Vec<_> = ui.get_recent_sessions().iter().map(|row| row.id).collect();
        assert_eq!(matches, [second.id.as_str(), first.id.as_str(), unused.id.as_str()]);

        let opened = Rc::new(RefCell::new(Vec::new()));
        let actions = opened.clone();
        ui.on_connect_session(move |id| actions.borrow_mut().push(id));
        settle(&surface);
        // Focus the search field and use the panel's keyboard navigation.
        click(350., 224.);
        ui.set_recent_session_selected(0);
        key(&surface, Key::DownArrow);
        key(&surface, Key::Return);
        assert_eq!(
            opened.borrow().as_slice(),
            &[SharedString::from(first.id.as_str())]
        );

        for _ in 0..2 {
            click(350., 306.);
        }
        assert_eq!(
            opened.borrow().as_slice(),
            &[
                SharedString::from(first.id.as_str()),
                SharedString::from(second.id.as_str()),
            ]
        );

        search("203.0.113.8");
        key(&surface, Key::Return);
        assert_eq!(opened.borrow().last().unwrap().as_str(), unused.id.as_str());
        search("");
        assert!(!ui.get_home_search_active());
        assert_eq!(ui.get_recent_sessions().row_count(), 2);
        assert_eq!(ui.get_recent_sessions().row_data(0).unwrap().id, second.id.as_str());

        // Right-clicking the second row should target it even when the first is selected.
        let right_click = |y| {
            let position = slint::LogicalPosition::new(350., ui.get_content_origin_y() + y);
            let button = PointerEventButton::Right;
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
            settle(&surface);
        };
        let copied = Rc::new(RefCell::new(SharedString::new()));
        let received = copied.clone();
        ui.on_copy_text(move |host| *received.borrow_mut() = host);
        settle(&surface);
        right_click(338.);
        assert_eq!(ui.get_recent_session_selected(), 1);
        click(380., 442.);
        settle(&surface);
        assert_eq!(copied.borrow().as_str(), first.host);
        right_click(338.);
        click(380., 526.); // Move up, independently of saved group order.
        settle(&surface);
        assert_eq!(ui.get_recent_session_selected(), 0);
        assert_eq!(ui.get_recent_sessions().row_data(0).unwrap().id, first.id.as_str());
        let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk["recent_session_order"][0], first.id);
        assert_eq!(disk["sessions"][0]["group"], "JP");
        search("web");
        ui.invoke_reorder_recent(first.id.as_str().into(), 1);
        search("");
        assert_eq!(ui.get_recent_sessions().row_data(0).unwrap().id, first.id.as_str());
        ui.invoke_record_recent_session(second.id.as_str().into());
        assert_eq!(ui.get_recent_sessions().row_data(0).unwrap().id, second.id.as_str());
        settle(&surface);
        click(350., 338.);
        key(&surface, Key::F2);
        settle(&surface);
        key(&surface, "Renamed");
        key(&surface, Key::Return);
        settle(&surface);
        assert_eq!(store.borrow().get(&first.id).unwrap().name, "Renamed");
        assert_eq!(ui.get_recent_sessions().row_data(1).unwrap().name, "Renamed");
        right_click(338.);
        click(380., 496.); // Move to → default
        settle(&surface);
        click(380., 384.);
        settle(&surface);
        assert!(store.borrow().get(&first.id).unwrap().group.is_empty());
        right_click(338.);
        click(380., 468.); // Duplicate
        settle(&surface);
        assert_eq!(store.borrow().sessions().len(), 4);
        assert_eq!(ui.get_recent_sessions().row_count(), 2);
        right_click(338.);
        click(380., 580.); // Delete the original, not the duplicate.
        settle(&surface);
        assert!(store.borrow().get(&first.id).is_none());
        assert_eq!(ui.get_recent_sessions().row_count(), 1);
        assert_eq!(ui.get_recent_sessions().row_data(0).unwrap().id, second.id.as_str());

        std::fs::remove_file(path).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_searches_ip_addresses_across_groups_and_main_window_filter() {
    std::thread::spawn(|| {
        let (main, _, windows) = host();
        let picker = QuickConnectWindow::new().unwrap();
        let path = std::env::temp_dir().join(format!("quick-ip-search-{}.json", uuid::Uuid::new_v4()));
        let mut ipv4 = Session::new_empty();
        ipv4.name = "Web server".into();
        ipv4.host = "192.0.2.18".into();
        ipv4.port = 2222;
        ipv4.user = "root".into();
        ipv4.group = "Web".into();
        let mut ipv6 = Session::new_empty();
        ipv6.name = "IPv6 server".into();
        ipv6.host = "2001:db8::4".into();
        ipv6.port = 22;
        ipv6.group = "Lab".into();
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![ipv4.clone(), ipv6.clone()],
        )));
        let sessions = Rc::new(VecModel::default());
        main.set_sessions(ModelRc::from(sessions.clone()));
        wire_fixture_sessions(&main, store.clone(), sessions.clone());
        quick_connect::wire(&main, &picker, store, sessions.clone());
        main.invoke_host_search_changed("IPv6 server".into());
        assert!(sessions.iter().all(|row| row.id != ipv4.id.as_str()));
        main.invoke_open_quick_connect();
        let surface = windows.borrow()[1].clone();
        surface.set_size(slint::PhysicalSize::new(1000, 850));
        picker.set_group("Lab".into());
        picker.invoke_refresh();
        settle(&surface);
        for ch in ["1", "9", "2", ".", "0", ".", "2"] {
            key(&surface, ch);
        }
        assert_eq!(picker.get_query(), "192.0.2");
        assert_eq!(picker.get_rows().row_count(), 1);
        assert_eq!(picker.get_rows().row_data(0).unwrap().id, ipv4.id.as_str());

        for (query, expected) in [
            ("192.0.2.18", ipv4.id.as_str()),
            ("192.0.2.18:2222", ipv4.id.as_str()),
            (" root@192.0.2.18:2222 ", ipv4.id.as_str()),
            ("2001:DB8::4", ipv6.id.as_str()),
            ("[2001:0db8:0:0:0:0:0:4]:22", ipv6.id.as_str()),
        ] {
            picker.set_query(query.into());
            picker.invoke_refresh();
            assert_eq!(picker.get_rows().row_count(), 1, "{query}");
            assert_eq!(picker.get_rows().row_data(0).unwrap().id, expected, "{query}");
        }
        picker.set_query("192.0.2.18:22".into());
        picker.invoke_refresh();
        assert_eq!(picker.get_rows().row_count(), 0);
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_select_search_activate_and_restore() {
    std::thread::spawn(|| {
        let (main, main_surface, windows) = host();
        let popup = QuickConnectWindow::new().unwrap();
        let sessions = Rc::new(VecModel::from(vec![
            SessionInfo {
                group_header: "east".into(),
                group: "east".into(),
                id: "a".into(),
                name: "First".into(),
                host: "one.example".into(),
                ..Default::default()
            },
            SessionInfo {
                group_header: "west".into(),
                group: "west".into(),
                id: "b".into(),
                name: "Second".into(),
                host: "two.example".into(),
                ..Default::default()
            },
        ]));
        let path =
            std::env::temp_dir().join(format!("quick-connect-{}.json", uuid::Uuid::new_v4()));
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![],
        )));
        wire_fixture_sessions(&main, store.clone(), sessions.clone());
        quick_connect::wire(&main, &popup, store.clone(), sessions);
        let connected = Rc::new(RefCell::new(Vec::new()));
        let received = connected.clone();
        main.on_connect_session(move |id| received.borrow_mut().push(id.to_string()));
        main.invoke_open_quick_connect();
        let surface = windows.borrow()[1].clone();
        surface.set_size(slint::PhysicalSize::new(1000, 850));
        settle(&surface);
        assert!(popup.window().is_visible());
        popup.set_group("east".into());
        popup.invoke_refresh();
        assert_eq!(popup.get_rows().row_count(), 1);
        for c in ["t", "w", "o"] {
            key(&surface, c);
        }
        assert_eq!(popup.get_query(), "two");
        assert_eq!(popup.get_rows().row_data(0).unwrap().id, "b");
        let title_height = if cfg!(target_os = "macos") { 28. } else { 38. };
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            surface.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            surface.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
        };
        if cfg!(target_os = "macos") {
            click(950., 20.);
            assert!(
                !main.get_dialog_open(),
                "title strip must be clear of toolbar controls"
            );
        }
        click(950., title_height + 24.);
        assert!(main.get_dialog_open());
        assert!(!popup.window().is_visible());
        settle(&main_surface);
        key(&main_surface, Key::Escape);
        assert!(!main.get_dialog_open());
        assert!(popup.window().is_visible());
        assert_eq!(popup.get_group(), "east");
        assert_eq!(popup.get_query(), "two");
        assert_eq!(
            popup
                .get_rows()
                .row_data(popup.get_selected() as usize)
                .unwrap()
                .id,
            "b"
        );
        assert!(connected.borrow().is_empty());
        key(&surface, Key::Return);
        assert_eq!(&*connected.borrow(), &["b"]);
        assert!(!popup.window().is_visible());

        main.invoke_open_quick_connect();
        assert_eq!(popup.get_group(), "west");
        assert!(popup.get_query().is_empty());
        popup.set_group("".into());
        popup.invoke_refresh();
        main.invoke_open_quick_connect();
        key(&surface, Key::UpArrow);
        key(&surface, Key::DownArrow);
        assert_eq!(popup.get_selected(), 1);
        key(&surface, Key::Escape);
        main.invoke_open_quick_connect();
        assert_eq!(popup.get_selected(), 1);
        settle(&surface);
        click(230., title_height + 93.);
        assert_eq!(
            popup.get_selected(),
            0,
            "single click selects the first row"
        );
        assert_eq!(connected.borrow().len(), 1);
        click(230., title_height + 93.);
        assert_eq!(&*connected.borrow(), &["b", "a"]);
        assert!(!popup.window().is_visible());
        main.invoke_new_session_clicked();
        main.invoke_session_dialog_cancel();
        assert!(
            !popup.window().is_visible(),
            "a separately opened editor must not summon the picker"
        );
        let saved: crate::config::ConfigFile =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.quick_connect.session, "a");
        assert_eq!(saved.quick_connect.size, Some((1000., 850.)));
        assert!(saved.quick_connect.position.is_some());
        std::fs::remove_file(path).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn copied_ip_feedback_expires_after_the_latest_click() {
    std::thread::spawn(|| {
        let (ui, window, _) = host();
        ui.set_custom_titlebar(false);
        ui.set_conn_host("192.0.2.18".into());
        ui.set_conn_state(1);
        ui.set_dock_panels(ModelRc::new(VecModel::from(vec![
            crate::ui::PanelGeomInfo {
                kind: "sidebar".into(),
                edge: "left".into(),
                x: 0.,
                y: 0.,
                w: 228.,
                h: 850.,
            },
        ])));
        let copies = Rc::new(Cell::new(0));
        let received = copies.clone();
        ui.on_copy_text(move |host| {
            assert_eq!(host, "192.0.2.18");
            received.set(received.get() + 1);
        });
        let position = slint::LogicalPosition::new(195., 37.);
        let click = || {
            window.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            window.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
        };
        let label = || {
            settle(&window);
            let mut pixels = vec![slint::Rgb8Pixel::default(); 1000 * 850];
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut pixels, 1000);
            });
            pixels
                .chunks_exact(1000)
                .take(50)
                .skip(24)
                .flat_map(|row| row[140..214].iter().copied())
                .collect::<Vec<_>>()
        };
        let original = label();
        click();
        assert_eq!(copies.get(), 1);
        let copied = label();
        assert_ne!(original, copied);
        std::thread::sleep(std::time::Duration::from_millis(850));
        click();
        assert_eq!(copies.get(), 2);
        std::thread::sleep(std::time::Duration::from_millis(850));
        assert_eq!(label(), copied);
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert_eq!(label(), original);
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_scrollbars_reach_hidden_folders_and_sessions() {
    std::thread::spawn(|| {
        let (_main, _, windows) = host();
        let popup = QuickConnectWindow::new().unwrap();
        popup.set_is_mac(false); // Exercise the custom frame and its edge hit areas.
        let rows: Vec<_> = (0..100)
            .map(|i| SessionInfo {
                id: i.to_string().into(),
                name: format!("Server {i}").into(),
                ..Default::default()
            })
            .collect();
        popup.set_rows(ModelRc::new(VecModel::from(rows)));
        let groups: Vec<SharedString> = (0..100).map(|i| format!("Group {i}").into()).collect();
        popup.set_groups(ModelRc::new(VecModel::from(groups)));
        popup.show().unwrap();
        let surface = windows.borrow().last().unwrap().clone();
        surface.set_size(slint::PhysicalSize::new(1000, 850));
        settle(&surface);
        let point = slint::LogicalPosition::new;
        let drag = |x, start, end| {
            surface.dispatch_event(WindowEvent::PointerPressed {
                position: point(x, start),
                button: PointerEventButton::Left,
            });
            surface.dispatch_event(WindowEvent::PointerMoved {
                position: point(x, end),
            });
            surface.dispatch_event(WindowEvent::PointerReleased {
                position: point(x, end),
                button: PointerEventButton::Left,
            });
            settle(&surface);
        };
        let click = |x, y| drag(x, y, y);
        drag(992., 158., 775.);
        click(230., 790.);
        assert_eq!(popup.get_selected(), 99);
        drag(139., 125., 775.);
        click(45., 790.);
        assert_eq!(popup.get_group(), "Group 99");
        popup.invoke_choose(0);
        settle(&surface);
        click(230., 133.);
        assert_eq!(popup.get_selected(), 0);
        let closed = Rc::new(Cell::new(false));
        let result = closed.clone();
        popup.on_close_window(move || result.set(true));
        click(972., 17.);
        assert!(closed.get());
    })
    .join()
    .unwrap();
}

#[test]
fn background_ssh_tab_menu_uses_the_clicked_tab_and_its_live_connection_state() {
    std::thread::spawn(|| {
        let (ui, surface, _) = host();
        ui.set_dock_central_w(1000.);
        ui.set_dock_central_h(800.);
        let tab = |id: &str| TabInfo {
            id: id.into(),
            title: id.into(),
            title_len: id.len() as i32,
            kind: "terminal".into(),
            ssh_state: SshTabState::Connected,
            connected: true,
            ..Default::default()
        };
        let first = tab("current");
        let second = tab("background");
        ui.set_tabs(ModelRc::new(VecModel::from(vec![
            first.clone(),
            second.clone(),
        ])));
        ui.set_active_tab_id(first.id.clone());
        let pane = |tab: TabInfo, id, x| PaneInfo {
            id,
            x,
            w: 470.,
            h: 700.,
            focused: id == 0,
            active_id: tab.id.clone(),
            tabs: ModelRc::new(VecModel::from(vec![tab])),
            ..Default::default()
        };
        ui.set_panes(ModelRc::new(VecModel::from(vec![
            pane(first, 0, 0.),
            pane(second, 1, 475.),
        ])));

        let actions = Rc::new(RefCell::new(Vec::new()));
        let calls = actions.clone();
        ui.on_tab_reconnect(move |id| calls.borrow_mut().push(("connect", id)));
        let calls = actions.clone();
        ui.on_tab_disconnect(move |id| calls.borrow_mut().push(("disconnect", id)));
        let calls = actions.clone();
        ui.on_pane_tab_closed(move |pane, id| {
            assert_eq!(pane, 1);
            calls.borrow_mut().push(("close", id));
        });
        settle(&surface);
        let x = ui.get_content_origin_x() + 528.;
        let y = ui.get_content_origin_y() + 16.;
        let click = |button, position| {
            surface.dispatch_event(WindowEvent::PointerMoved { position });
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
            settle(&surface);
        };
        let open = || {
            click(
                PointerEventButton::Left,
                slint::LogicalPosition::new(x + 190., y + 320.),
            );
            click(PointerEventButton::Right, slint::LogicalPosition::new(x, y));
        };
        let choose = |dy| {
            click(
                PointerEventButton::Left,
                slint::LogicalPosition::new(x + 25., y + dy),
            )
        };
        let set_state = |state| update_tab_row(&ui, "background", |tab| tab.ssh_state = state);

        for state in [SshTabState::Connecting, SshTabState::Disconnecting] {
            set_state(state);
            open();
            choose(16.);
            open();
            choose(46.);
            assert!(actions.borrow().is_empty());
        }
        set_state(SshTabState::Connected);
        open();
        choose(16.);
        assert!(actions.borrow().is_empty());
        open();
        choose(46.);
        assert_eq!(
            actions.borrow().as_slice(),
            &[("disconnect", "background".into())]
        );
        open();
        set_state(SshTabState::Disconnected);
        settle(&surface);
        choose(16.);
        open();
        choose(46.);
        open();
        choose(245.);
        assert_eq!(
            actions.borrow().as_slice(),
            &[
                ("disconnect", "background".into()),
                ("connect", "background".into()),
                ("close", "background".into()),
            ]
        );
        assert_eq!(ui.get_active_tab_id(), "current");
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_context_actions_use_the_clicked_session() {
    std::thread::spawn(|| {
        let (main, main_surface, windows) = host();
        let popup = QuickConnectWindow::new().unwrap();
        let path = std::env::temp_dir().join(format!("quick-edit-{}.json", uuid::Uuid::new_v4()));
        let mut a = Session::new_empty();
        a.host = "first.example".into();
        a.name = "First".into();
        let mut b = Session::new_empty();
        b.host = "second.example".into();
        b.name = "Second".into();
        b.port = 2222;
        b.last_used = Some("2026-01-02T03:04:05Z".into());
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![a.clone(), b.clone()],
        )));
        let sessions = Rc::new(VecModel::default());
        sync_sessions_to_model(&store.borrow(), &sessions);
        let registry = wire_fixture_sessions(&main, store.clone(), sessions.clone());
        quick_connect::wire_recent(&main, store.clone(), registry);
        // Keep the model held by the already visible home list throughout the edit.
        let home = main.get_recent_sessions();
        assert_eq!(home.row_data(0).unwrap().host, "second.example");
        quick_connect::wire(&main, &popup, store.clone(), sessions);
        main.invoke_open_quick_connect();
        let surface = windows.borrow()[1].clone();
        surface.set_size(slint::PhysicalSize::new(1000, 850));
        popup.set_group("default".into());
        popup.invoke_refresh();
        fn click(surface: &MinimalSoftwareWindow, button: PointerEventButton, x: f32, y: f32) {
            let position = slint::LogicalPosition::new(x, y);
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
        }
        let connected = Rc::new(RefCell::new(Vec::new()));
        let received = connected.clone();
        main.on_connect_session(move |id| received.borrow_mut().push(id.to_string()));
        let copied = Rc::new(RefCell::new(Vec::new()));
        let received = copied.clone();
        main.on_copy_text(move |address| received.borrow_mut().push(address));
        popup.set_is_mac(false);
        settle(&surface);
        popup.invoke_choose(0);
        click(&surface, PointerEventButton::Right, 250., 164.);
        settle(&surface);
        click(&surface, PointerEventButton::Left, 280., 278.);
        settle(&surface);
        assert_eq!(copied.borrow().as_slice(), &["second.example"]);
        assert!(popup.window().is_visible());
        assert!(connected.borrow().is_empty());

        click(&surface, PointerEventButton::Right, 250., 164.);
        settle(&surface);
        click(&surface, PointerEventButton::Left, 280., 182.);
        settle(&main_surface);
        assert_eq!(connected.borrow().as_slice(), &[b.id.as_str()]);
        assert!(!popup.window().is_visible());

        main.invoke_open_quick_connect();
        for mac in [false, true] {
            popup.set_is_mac(mac);
            let row_y = if mac { 154. } else { 164. };
            settle(&surface);
            popup.invoke_choose(0);
            click(&surface, PointerEventButton::Right, 250., row_y);
            settle(&surface);
            assert!(!main.get_dialog_open());
            surface.dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(280., row_y + 50.),
            });
            settle(&surface);
            key(&surface, Key::Return);
            settle(&main_surface);
            assert!(main.get_dialog_open(), "Edit must open the session form");
            assert_eq!(main.get_dialog_id(), b.id.as_str());
            assert_eq!(main.get_dialog_host(), "second.example");
            assert!(!popup.window().is_visible());
            main.set_dialog_name("Edited".into());
            if !mac {
                key(&main_surface, Key::Escape);
                assert!(popup.window().is_visible());
                assert_eq!(store.borrow().get(&b.id).unwrap().name, "Second");
                assert_eq!(home.row_data(0).unwrap().name, "Second");
            } else {
                main.set_dialog_host("updated.example".into());
                main.set_dialog_user("admin".into());
                main.set_dialog_group("Lab".into());
                // In the 850px fixture the form reaches its height limit; the
                // pinned Save button is always in the bottom-right of the card.
                click(&main_surface, PointerEventButton::Left, 660., 801.);
                settle(&main_surface);
                assert!(!main.get_dialog_open(), "Save should dismiss the form");
                assert_eq!(store.borrow().get(&b.id).unwrap().name, "Edited");
                assert_eq!(store.borrow().get(&a.id).unwrap().name, "First");
                let row = home.row_data(0).unwrap();
                assert_eq!(row.id, b.id.as_str());
                assert_eq!(row.name, "Edited");
                assert_eq!(row.host, "updated.example");
                assert_eq!(row.user, "admin");
                assert_eq!(row.group, "Lab");
                assert_eq!(main.get_recent_session_selected(), 0);
                // Editing the host can also remove the selected row from an active search.
                main.set_recent_session_query("updated.example".into());
                main.invoke_refresh_recent_sessions();
                assert_eq!(home.row_count(), 1);
                main.invoke_open_quick_connect();
                popup.invoke_manage("edit".into(), b.id.as_str().into(), "Lab".into());
                settle(&main_surface);
                main.set_dialog_host("second.example".into());
                click(&main_surface, PointerEventButton::Left, 660., 801.);
                settle(&main_surface);
                assert!(!main.get_dialog_open());
                assert_eq!(main.get_recent_session_query(), "updated.example");
                assert_eq!(home.row_count(), 0);
                assert_eq!(main.get_recent_session_selected(), -1);
            }
        }

        main.set_custom_titlebar(false);
        main.set_sessions(ModelRc::new(VecModel::from(vec![SessionInfo {
            id: b.id.clone().into(),
            name: "Edited".into(),
            host: "second.example".into(),
            port: 2222,
            group: "default".into(),
            group_header: "default".into(),
            ..Default::default()
        }])));
        main.set_dock_panels(ModelRc::new(VecModel::from(vec![crate::ui::PanelGeomInfo {
            kind: "welcome".into(),
            edge: "left".into(),
            x: 0.,
            y: 0.,
            w: 285.,
            h: 500.,
        }])));
        settle(&main_surface);
        click(&main_surface, PointerEventButton::Right, 80., 200.);
        settle(&main_surface);
        click(&main_surface, PointerEventButton::Left, 105., 248.);
        settle(&main_surface);
        assert_eq!(copied.borrow().as_slice(), &["second.example", "second.example"]);
        assert_eq!(connected.borrow().as_slice(), &[b.id.as_str()]);
        std::fs::remove_file(path).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_refreshes_when_an_external_process_renames_a_session() {
    std::thread::spawn(|| {
        let (main, surface, _) = host();
        let picker = QuickConnectWindow::new().unwrap();
        let path = std::env::temp_dir().join(format!("quick-external-{}.json", uuid::Uuid::new_v4()));
        let mut saved = Session::new_empty();
        saved.name = "Original".into();
        saved.host = "192.0.2.18".into();
        saved.password = crate::config::Secret::new("synthetic-fixture");
        let mut writer = crate::config::fixture_store(path.clone(), vec![saved.clone()]);
        writer.save().unwrap();
        let mut desktop = crate::config::fixture_store(path.clone(), vec![saved.clone()]);
        *desktop.disk_snapshot.get_mut() = writer.disk_snapshot.borrow().clone();
        let desktop = Rc::new(RefCell::new(desktop));
        let sessions = Rc::new(VecModel::default());
        sync_sessions_to_model(&desktop.borrow(), &sessions);
        main.set_sessions(ModelRc::from(sessions.clone()));
        let registry = wire_fixture_sessions(&main, desktop.clone(), sessions.clone());
        quick_connect::wire(&main, &picker, desktop.clone(), sessions);
        let _watcher = session_callbacks::watch_session_names(desktop.clone(), registry);
        main.invoke_open_quick_connect();
        picker.set_group("default".into());
        picker.invoke_refresh();
        assert_eq!(picker.get_rows().row_data(0).unwrap().name, "Original");

        assert!(writer.rename_session(&saved.id, "Renamed externally").unwrap());
        let main_row = || main.get_sessions().iter().find(|row| row.id == saved.id.as_str()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while main_row().name != "Renamed externally" && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            settle(&surface);
        }
        assert_eq!(main_row().name, "Renamed externally");
        assert!(picker.window().is_visible());
        let selected = picker.get_rows().row_data(picker.get_selected() as usize).unwrap();
        assert_eq!(selected.id, saved.id.as_str());
        assert_eq!(selected.name, "Renamed externally");
        // The desktop adopted the revision too, so its next save can succeed.
        desktop.borrow_mut().cache.download_dir = "/example/downloads".into();
        desktop.borrow().save().unwrap();
        let config: crate::config::ConfigFile =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(config.download_dir, "/example/downloads");
        assert_eq!(config.sessions[0].name, "Renamed externally");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn quick_connect_f2_and_context_rename_saved_session() {
    std::thread::spawn(|| {
        let (main, _, windows) = host();
        let popup = QuickConnectWindow::new().unwrap();
        let path = std::env::temp_dir().join(format!("quick-rename-{}.json", uuid::Uuid::new_v4()));
        let mut saved = Session::new_empty();
        saved.name = "Original".into();
        saved.host = "8.8.8.8".into();
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![saved.clone()],
        )));
        let sessions = Rc::new(VecModel::default());
        sync_sessions_to_model(&store.borrow(), &sessions);
        wire_fixture_sessions(&main, store.clone(), sessions.clone());
        quick_connect::wire(&main, &popup, store.clone(), sessions);
        main.invoke_open_quick_connect();
        popup.set_is_mac(false);
        popup.set_group("default".into());
        popup.invoke_refresh();
        let surface = windows.borrow()[1].clone();
        surface.set_size(slint::PhysicalSize::new(1000, 850));
        settle(&surface);
        key(&surface, Key::F2);
        settle(&surface);
        assert_eq!(popup.get_rename_id(), saved.id.as_str());
        key(&surface, "X");
        assert_eq!(
            popup.get_rename_value(),
            "X",
            "typing replaces the selected name"
        );
        key(&surface, Key::Escape);
        assert_eq!(popup.get_rename_id(), "");
        assert_eq!(store.borrow().get(&saved.id).unwrap().name, "Original");
        fn click(surface: &MinimalSoftwareWindow, button: PointerEventButton, x: f32, y: f32) {
            let position = slint::LogicalPosition::new(x, y);
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
        }
        click(&surface, PointerEventButton::Right, 250., 132.);
        settle(&surface);
        click(&surface, PointerEventButton::Left, 280., 213.);
        settle(&surface);
        assert_eq!(popup.get_rename_value(), "Original");
        popup.set_rename_value("  ".into());
        key(&surface, Key::Return);
        assert_eq!(popup.get_rename_id(), saved.id.as_str());
        popup.set_rename_value(" New name ".into());
        key(&surface, Key::Return);
        settle(&surface);
        assert!(popup.window().is_visible());
        assert_eq!(popup.get_rename_id(), "");
        assert_eq!(popup.get_rows().row_data(0).unwrap().name, "New name");
        let s = store.borrow();
        assert_eq!(s.get(&saved.id).unwrap().host, saved.host);
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk["sessions"][0]["name"], "New name");
        std::fs::remove_file(path).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn key_library_select_save_reopen_and_legacy_source() {
    std::thread::spawn(|| {
        let (ui, surface, _) = host();
        let path = std::env::temp_dir().join(format!("key-editor-{}.json", uuid::Uuid::new_v4()));
        let mut legacy = Session::new_empty();
        legacy.auth = AuthMethod::Key;
        legacy.private_key_path = path.with_extension("missing").to_string_lossy().into();
        let store = Rc::new(RefCell::new(crate::config::fixture_store(
            path.clone(),
            vec![legacy.clone()],
        )));
        wire_fixture_sessions(&ui, store.clone(), Default::default());
        ui.invoke_edit_session(legacy.id.clone().into());
        let identity = ui.get_dialog_legacy_key();
        assert_eq!(identity.source.as_str(), t("外部私钥文件", "External key file"));
        assert_eq!(ui.get_dialog_key_path().as_str(), legacy.private_key_path);
        assert_eq!(
            identity.name.as_str(),
            std::path::Path::new(&legacy.private_key_path)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        );
        ui.set_dialog_open(false);
        ui.invoke_new_session_clicked();
        ui.set_dialog_host("fixture.invalid".into());
        ui.set_dialog_auth("key".into());
        ui.invoke_open_key_manager();
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/ppk-v3-ed25519.ppk"
        );
        let external = path.with_extension("ppk");
        std::fs::copy(file, &external).unwrap();
        assert_eq!(
            ui.invoke_library_change(
                "import".into(),
                external.to_string_lossy().as_ref().into(),
                "Tokyo operations".into(),
                "".into()
            ),
            ""
        );
        std::fs::remove_file(external).unwrap();
        let row = ui.get_library_rows().row_data(0).unwrap();
        assert_eq!(row.algorithm, "ED25519");
        assert_eq!(row.bits, 256);
        assert!(row.fingerprint.starts_with("SHA256:"));
        settle(&surface);
        fn click(surface: &MinimalSoftwareWindow, x: f32, y: f32) {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            surface.dispatch_event(WindowEvent::PointerPressed { position, button });
            surface.dispatch_event(WindowEvent::PointerReleased { position, button });
        }
        click(&surface, 720., 602.);
        assert!(
            !ui.get_library_open(),
            "Use selected key closes only the manager"
        );
        assert_eq!(ui.get_dialog_library_id(), row.fingerprint);
        let id = ui.get_dialog_id();
        settle(&surface);
        click(&surface, 660., 801.);
        settle(&surface);
        assert!(!ui.get_dialog_open(), "save the new session");
        assert_eq!(
            store.borrow().get(&id).unwrap().library_key,
            row.fingerprint.as_str()
        );
        ui.invoke_edit_session(id.clone());
        assert_eq!(ui.get_dialog_library_id(), row.fingerprint);
        assert_eq!(ui.get_library_rows().row_data(0).unwrap().refs, 1);
        assert_eq!(ui.get_dialog_key_inline(), "");
        ui.invoke_open_key_manager();
        assert_eq!(
            ui.invoke_library_change(
                "rename".into(),
                row.fingerprint.clone(),
                "Production".into(),
                "".into()
            ),
            ""
        );
        assert_eq!(
            ui.get_library_rows().row_data(0).unwrap().name,
            "Production"
        );
        assert!(!ui
            .invoke_library_change("delete".into(), row.fingerprint, "".into(), "".into())
            .is_empty());
        settle(&surface);
        key(&surface, Key::Escape);
        assert!(!ui.get_library_open());
        assert!(ui.get_dialog_open());
        std::fs::remove_file(path).unwrap();
    })
    .join()
    .unwrap();
}
