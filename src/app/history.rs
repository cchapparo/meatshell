//! One recording path for terminal hooks, the command bar and quick commands.
use super::*;

fn publish_history(window: &AppWindow, store: &Rc<RefCell<ConfigStore>>, error: &str) {
    let update = |w: &AppWindow| {
        w.set_command_history(history_model(&store.borrow()));
        if w.get_command_popup_open() {
            w.invoke_refresh_command_popup();
        }
        set_history_view(w, &store.borrow(), w.get_history_query().as_str());
        w.set_history_save_error(error.into());
    };
    update(window);
    NEW_WINDOW_CORE.with(|core| {
        if let Some(core) = core.borrow().as_ref() {
            core.registry.for_each(|weak| {
                if let Some(w) = weak.upgrade() {
                    update(&w);
                }
            });
        }
    });
}

fn finish_history_write(
    window: &AppWindow,
    store: &Rc<RefCell<ConfigStore>>,
    result: anyhow::Result<()>,
) {
    let error = if let Err(error) = result {
        tracing::error!("Command history could not be saved: {error:#}");
        t("历史尚未保存，正在重试；关闭程序前请检查配置目录是否可写。", "History has not been saved; retrying. Check that the profile directory is writable before quitting.").to_string()
    } else {
        String::new()
    };
    publish_history(window, store, &error);
    if !error.is_empty() && !window.get_history_retry_pending() {
        window.set_history_retry_pending(true);
        let weak = window.as_weak();
        let store = store.clone();
        slint::Timer::single_shot(std::time::Duration::from_secs(5), move || {
            let window = weak.upgrade().or_else(|| {
                NEW_WINDOW_CORE.with(|core| {
                    core.borrow()
                        .as_ref()
                        .and_then(|core| core.registry.newest())
                        .and_then(|weak| weak.upgrade())
                })
            });
            let Some(w) = window else { return };
            w.set_history_retry_pending(false);
            let result = store.borrow_mut().flush_command_history();
            finish_history_write(&w, &store, result);
        });
    }
}

pub(super) fn record_history(
    window: &AppWindow,
    store: &Rc<RefCell<ConfigStore>>,
    command: String,
) {
    let result = store.borrow_mut().record_command_history(command);
    finish_history_write(window, store, result);
}

pub(super) fn remove_history(window: &AppWindow, store: &Rc<RefCell<ConfigStore>>, command: &str) {
    let result = store.borrow_mut().delete_command_history(command);
    finish_history_write(window, store, result);
}

pub(super) fn clear_history(window: &AppWindow, store: &Rc<RefCell<ConfigStore>>) {
    let result = store.borrow_mut().clear_saved_command_history();
    finish_history_write(window, store, result);
}

pub(super) fn wire_history_actions(
    window: &AppWindow,
    handles: Rc<RefCell<HashMap<String, SessionHandle>>>,
    store: Rc<RefCell<ConfigStore>>,
) {
    // --- Command bar (#55): run command + quick-command management ---------
    {
        let handles_rc = handles.clone();
        let store_rc = store.clone();
        let weak = window.as_weak();
        window.on_run_command(
            move |tab_id: SharedString, cmd: SharedString, to_all: bool| {
                let (history_line, bytes) = encode_command_bar_input(&cmd);
                {
                    let h = handles_rc.borrow();
                    if to_all {
                        for handle in h.values() {
                            handle.send_raw(bytes.clone());
                        }
                    } else if let Some(handle) = h.get(tab_id.as_str()) {
                        handle.send_raw(bytes);
                    }
                }
                if let Some(line) = history_line {
                    if let Some(w) = weak.upgrade() {
                        record_history(&w, &store_rc, line);
                    }
                }
            },
        );
    }
    {
        let store = store.clone();
        let weak = window.as_weak();
        window.on_clear_command_history(move || {
            if let Some(w) = weak.upgrade() {
                clear_history(&w, &store);
            }
        });
    }
    {
        let store = store.clone();
        let weak = window.as_weak();
        window.on_delete_history(move |i: i32| {
            let Some(w) = weak.upgrade() else { return };
            let command = usize::try_from(i)
                .ok()
                .and_then(|i| store.borrow().command_history().get(i).cloned());
            if let Some(command) = command {
                remove_history(&w, &store, &command);
            }
        });
    }
    {
        let store = store.clone();
        let weak = window.as_weak();
        window.on_search_history(move |query| {
            if let Some(w) = weak.upgrade() {
                w.set_history_query(query.clone());
                set_history_view(&w, &store.borrow(), &query);
            }
        });
    }
    {
        let store = store.clone();
        let weak = window.as_weak();
        window.on_delete_history_cmd(move |command| {
            if let Some(w) = weak.upgrade() {
                remove_history(&w, &store, &command);
            }
        });
    }
    let weak = window.as_weak();
    window.on_reload_command_history(move || {
        if let Some(w) = weak.upgrade() {
            let result = store.borrow_mut().refresh_command_history();
            if let Err(error) = result {
                tracing::warn!("History refresh failed: {error:#}");
            }
            publish_history(&w, &store, w.get_history_save_error().as_str());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    struct Backend;
    impl slint::platform::Platform for Backend {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    #[test]
    fn history_all_input_paths_refresh_open_views_across_windows_and_persist_after_retry() {
        std::thread::spawn(|| {
            slint::platform::set_platform(Box::new(Backend)).unwrap();
            let one = AppWindow::new().unwrap();
            let two = AppWindow::new().unwrap();
            let dir = std::env::temp_dir().join(format!("ms-history-ui-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("sessions.json");
            let store = Rc::new(RefCell::new(crate::config::fixture_store(
                path.clone(),
                vec![],
            )));
            store.borrow().save().unwrap();
            let core = Rc::new(AppCore {
                runtime: Arc::new(tokio::runtime::Runtime::new().unwrap()),
                store: store.clone(),
                registry: Rc::new(WindowRegistry::default()),
                window_states: Default::default(),
                tab_routes: Default::default(),
                first_window_done: Cell::new(true),
                update: Default::default(),
            });
            core.registry.register(one.as_weak());
            core.registry.register(two.as_weak());
            NEW_WINDOW_CORE.with(|c| *c.borrow_mut() = Some(core.clone()));
            HISTORY_STORE.with(|s| *s.borrow_mut() = Some(store.clone()));
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
            let handles = Rc::new(RefCell::new(HashMap::from([(
                "one".into(),
                SessionHandle {
                    tab_id: "one".into(),
                    commands: sender,
                    join: core.runtime.spawn(async {}),
                },
            )])));
            wire_history_actions(&one, handles.clone(), store.clone());
            wire_history_actions(&two, handles, store.clone());
            crate::app::command_popup::wire(&two);
            for ui in [&one, &two] {
                ui.set_tabs(ModelRc::new(VecModel::from(vec![TabInfo {
                    id: "one".into(),
                    kind: "terminal".into(),
                    connected: true,
                    ..Default::default()
                }])));
                ui.set_terminals(ModelRc::new(VecModel::from(vec![TerminalState {
                    id: "one".into(),
                    ..Default::default()
                }])));
                ui.set_active_tab_id("one".into());
            }
            two.invoke_toggle_command_popup();
            assert!(two.get_command_popup_open());
            two.set_command_popup_query("docker".into());
            two.invoke_search_history("docker".into());
            one.invoke_run_command("one".into(), "docker ps".into(), false);
            match receiver.try_recv().unwrap() {
                SessionCommand::RawInput(bytes) => assert_eq!(bytes, b"docker ps\n"),
                _ => panic!("input expected"),
            }
            assert_eq!(two.get_command_popup_rows().row_count(), 1);
            assert_eq!(two.get_history_view().row_count(), 1);
            let editor = EditorWindow::new().unwrap();
            crate::app::session_event::apply_session_event_to_window(
                &one,
                &editor,
                1,
                "one",
                SessionEvent::CommandRan("pwd".into()),
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &Default::default(),
            );
            assert_eq!(one.get_command_history().row_count(), 2);
            assert_eq!(two.get_command_popup_rows().row_count(), 1); // active search preserved
            one.invoke_run_command("one".into(), "echo first\necho second".into(), false);
            assert_eq!(
                store.borrow().command_history().last().unwrap(),
                "echo first\necho second"
            );
            let good = std::fs::read(&path).unwrap();
            std::fs::write(&path, b"broken").unwrap();
            one.invoke_run_command("one".into(), "pending".into(), false);
            assert!(!one.get_history_save_error().is_empty());
            assert!(!two.get_history_save_error().is_empty());
            std::fs::write(&path, good).unwrap();
            one.invoke_run_command("one".into(), "recovered".into(), false);
            assert!(one.get_history_save_error().is_empty());
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                saved["command_history"],
                serde_json::json!([
                    "docker ps",
                    "pwd",
                    "echo first\necho second",
                    "pending",
                    "recovered"
                ])
            );
            let mut outside = crate::config::fixture_store(path.clone(), vec![]);
            outside
                .record_command_history("another instance".into())
                .unwrap();
            two.invoke_toggle_command_popup();
            two.invoke_toggle_command_popup();
            assert_eq!(two.get_command_history().row_count(), 6);
            one.invoke_delete_history_cmd("docker ps".into());
            assert_eq!(two.get_history_view().row_count(), 0);
            assert_eq!(two.get_command_history().row_count(), 5);
            two.invoke_clear_command_history();
            assert_eq!(one.get_command_history().row_count(), 0);
            assert!(store.borrow().command_history().is_empty());
            NEW_WINDOW_CORE.with(|c| *c.borrow_mut() = None);
            HISTORY_STORE.with(|s| *s.borrow_mut() = None);
            let _ = std::fs::remove_dir_all(dir);
        })
        .join()
        .unwrap();
    }
}
