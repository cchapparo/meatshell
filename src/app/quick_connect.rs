//! Each main window owns one native session picker. Connections and management
//! actions go through its original callbacks so prompts belong to the same window.
use super::*;
use crate::config::QuickConnectPreferences;
use crate::ssh::ssh_cli::parse_endpoint;
use std::net::IpAddr;

fn matching_sessions(input: &str) -> impl Fn(&SessionInfo) -> bool {
    let input = input.trim();
    let query = input.to_lowercase();
    let endpoint = parse_endpoint(input, true).ok();
    let address = endpoint
        .as_ref()
        .and_then(|endpoint| endpoint.host.parse::<IpAddr>().ok())
        .map(|address| address.to_canonical());
    move |row| {
        row.name.to_lowercase().contains(&query)
            || row.host.to_lowercase().contains(&query)
            || endpoint.as_ref().is_some_and(|endpoint| {
                if row.builtin
                    || !row.serial_detail.is_empty()
                    || endpoint.port.is_some_and(|port| i32::from(port) != row.port)
                    || endpoint.user.as_deref().is_some_and(|user| user != row.user.as_str())
                {
                    return false;
                }
                let host = row.host.trim_start_matches('[').trim_end_matches(']');
                host.eq_ignore_ascii_case(&endpoint.host)
                    || address.is_some_and(|address| {
                        host.parse::<IpAddr>()
                            .is_ok_and(|host| host.to_canonical() == address)
                    })
            })
    }
}

fn refresh(picker: &QuickConnectWindow, sessions: &VecModel<SessionInfo>, preferred: &str) {
    picker.invoke_dismiss_menu();
    let group = picker.get_group();
    let input = picker.get_query();
    let query = input.trim();
    let matches = matching_sessions(query);
    let mut groups = vec![SharedString::new()];
    let mut rows = Vec::new();
    for row in sessions.iter() {
        if !row.group_header.is_empty() && !groups.contains(&row.group_header) {
            groups.push(row.group_header.clone());
        }
        if !row.id.is_empty() {
            rows.push(row);
        }
    }
    let valid_group = groups.contains(&group);
    if !valid_group {
        picker.set_group(SharedString::new());
    }
    rows.retain(|row| {
        if query.is_empty() {
            !valid_group || group.is_empty() || row.group == group
        } else {
            matches(row)
        }
    });
    let selected = rows
        .iter()
        .position(|row| row.id == preferred)
        .or_else(|| (!rows.is_empty()).then_some(0));
    picker.set_move_groups(move_groups(&groups));
    picker.set_groups(ModelRc::from(groups.as_slice()));
    picker.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    picker.invoke_choose(selected.map(|index| index as i32).unwrap_or(-1));
}

fn move_groups(groups: &[SharedString]) -> ModelRc<SharedString> {
    let mut destinations = vec![SharedString::from("default")];
    destinations.extend(
        groups
            .iter()
            .filter(|g| !g.is_empty() && !is_reserved_session_group(g) && g.as_str() != "agents")
            .cloned(),
    );
    ModelRc::from(destinations.as_slice())
}

fn selected_id(picker: &QuickConnectWindow) -> SharedString {
    usize::try_from(picker.get_selected())
        .ok()
        .and_then(|i| picker.get_rows().row_data(i))
        .map(|row| row.id)
        .unwrap_or_default()
}

pub(super) fn wire_recent(
    main: &AppWindow,
    store: Rc<RefCell<ConfigStore>>,
    registry: Rc<WindowRegistry<slint::Weak<AppWindow>>>,
) {
    let owner = main.as_weak();
    let config = store.clone();
    // Keep the model bound to every home pane alive while the picker edits a session.
    let home = Rc::new(VecModel::<SessionInfo>::default());
    main.set_recent_sessions(ModelRc::from(home.clone()));
    main.on_refresh_recent_sessions(move || {
        let Some(window) = owner.upgrade() else { return };
        window.invoke_dismiss_recent_menu();
        let groups: Vec<_> = session_groups_model(&config.borrow()).iter().collect();
        window.set_recent_move_groups(move_groups(&groups));
        let selected = usize::try_from(window.get_recent_session_selected())
            .ok()
            .and_then(|index| home.row_data(index))
            .map(|row| row.id);
        let query = window.get_recent_session_query();
        let query = query.trim();
        let search = (!query.is_empty()).then(|| matching_sessions(query));
        window.set_home_search_active(search.is_some());
        let rows = home_session_rows(&config.borrow(), search);
        let next = selected
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .or_else(|| (!rows.is_empty()).then_some(0));
        // Notify existing delegates of field changes even when the IDs and order
        // stay the same. Reset only when the filter changes the number of rows.
        if home.row_count() == rows.len() {
            for (index, row) in rows.into_iter().enumerate() {
                if home.row_data(index).as_ref() != Some(&row) {
                    home.set_row_data(index, row);
                }
            }
        } else {
            home.set_vec(rows);
        }
        window.set_recent_session_selected(next.map_or(-1, |index| index as i32));
        window.window().request_redraw();
    });

    let owner = main.as_weak();
    let config = store.clone();
    let windows = registry.clone();
    main.on_reorder_recent(move |id, direction| {
        let Some(window) = owner.upgrade() else { return };
        if window.get_home_search_active() || !matches!(direction, -1 | 1) {
            return;
        }
        let mut order: Vec<_> = window
            .get_recent_sessions()
            .iter()
            .map(|row| row.id.to_string())
            .collect();
        let Some(index) = order.iter().position(|entry| entry == id.as_str()) else {
            return;
        };
        let Some(other) = index.checked_add_signed(direction as isize).filter(|&i| i < order.len()) else {
            return;
        };
        order.swap(index, other);
        {
            let mut store = config.borrow_mut();
            let previous = std::mem::replace(&mut store.cache.recent_session_order, order);
            if let Err(error) = store.save() {
                store.cache.recent_session_order = previous;
                tracing::warn!("save recent order: {error:#}");
                return;
            }
        }
        windows.for_each(|weak| {
            if let Some(window) = weak.upgrade() {
                window.invoke_refresh_recent_sessions();
            }
        });
    });

    main.on_record_recent_session(move |id| {
        let result = store.borrow_mut().record_session_use(id.as_str());
        match result {
            Ok(true) => registry.for_each(|weak| {
                if let Some(window) = weak.upgrade() {
                    window.invoke_refresh_recent_sessions();
                }
            }),
            Ok(false) => (),
            Err(error) => tracing::warn!("save recent session: {error:#}"),
        }
    });
    main.invoke_refresh_recent_sessions();
}

fn restore_geometry(
    main: &AppWindow,
    picker: &QuickConnectWindow,
    prefs: &QuickConnectPreferences,
) {
    let monitor = main
        .window()
        .with_winit_window(|native| {
            let saved = prefs.position.and_then(|(x, y)| {
                native.available_monitors().find(|monitor| {
                    let origin = monitor.position();
                    let size = monitor.size();
                    x >= origin.x
                        && y >= origin.y
                        && i64::from(x) < i64::from(origin.x) + i64::from(size.width)
                        && i64::from(y) < i64::from(origin.y) + i64::from(size.height)
                })
            });
            saved
                .or_else(|| native.current_monitor())
                .or_else(|| native.primary_monitor())
        })
        .flatten();
    let (width, height) = prefs.size.unwrap_or((760., 480.));
    let Some(monitor) = monitor else {
        if let Some((x, y)) = prefs.position {
            picker
                .window()
                .set_position(slint::PhysicalPosition::new(x, y));
        }
        picker
            .window()
            .set_size(slint::LogicalSize::new(width, height));
        return;
    };
    let scale = monitor.scale_factor() as f32;
    let origin = monitor.position();
    let screen = monitor.size();
    let width = width.clamp(490., (screen.width as f32 / scale - 16.).max(490.));
    let height = height.clamp(285., (screen.height as f32 / scale - 64.).max(285.));
    let w = (width * scale).round() as i32;
    let h = (height * scale).round() as i32;
    let owner = main.window().position();
    let size = main.window().size();
    let center = (
        owner.x + (size.width as i32 - w) / 2,
        owner.y + (size.height as i32 - h) / 2,
    );
    let (x, y) = prefs
        .position
        .filter(|&(x, y)| {
            x >= origin.x
                && y >= origin.y
                && i64::from(x) < i64::from(origin.x) + i64::from(screen.width)
                && i64::from(y) < i64::from(origin.y) + i64::from(screen.height)
        })
        .unwrap_or(center);
    picker
        .window()
        .set_size(slint::PhysicalSize::new(w as u32, h as u32));
    picker.window().set_position(slint::PhysicalPosition::new(
        x.clamp(origin.x, origin.x + (screen.width as i32 - w).max(0)),
        y.clamp(
            origin.y,
            origin.y + (screen.height as i32 - h - (36. * scale) as i32).max(0),
        ),
    ));
}

#[cfg(windows)]
fn install_picker_chrome(picker: &QuickConnectWindow) {
    use i_slint_backend_winit::{winit::event::WindowEvent, EventResult};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND, Graphics::Dwm::DwmExtendFrameIntoClientArea, UI::Controls::MARGINS,
    };

    // Slint can recreate the native window after hide/show. Apply once per
    // HWND and again on maximize/restore, never on every resize while dragging.
    let mut applied = None;
    picker.window().on_winit_window_event(move |window, event| {
        if matches!(event, WindowEvent::Destroyed) {
            applied = None;
        } else if applied.is_none()
            || matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(true))
        {
            window.with_winit_window(|native| {
                let Ok(handle) = native.window_handle() else {
                    return;
                };
                let RawWindowHandle::Win32(h) = handle.as_raw() else {
                    return;
                };
                let maximized = native.is_maximized();
                if applied == Some((h.hwnd, maximized)) {
                    return;
                }
                applied = Some((h.hwnd, maximized));

                // Ask DWM for a shadow without winit's non-client strip, which
                // can shift hit testing on Windows 10 (#193).
                let edge = if maximized { 0 } else { 1 };
                let margins = MARGINS {
                    cxLeftWidth: edge,
                    cxRightWidth: edge,
                    cyTopHeight: edge,
                    cyBottomHeight: edge,
                };
                // SAFETY: the borrowed Win32 window and margins live through this call.
                let hwnd = HWND(h.hwnd.get() as _);
                if let Err(err) = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) } {
                    tracing::warn!("quick connect window shadow: {err}");
                }
            });
        }
        EventResult::Propagate
    });
}

fn show_picker(picker: &QuickConnectWindow) {
    if !picker.window().is_visible() {
        if let Err(e) = picker.show() {
            tracing::warn!("show quick connect: {e}");
            return;
        }
        apply_window_chrome(picker.window());
    }
    picker.window().with_winit_window(|native| {
        native.set_minimized(false);
        native.focus_window();
    });
    picker.invoke_focus_search();
}

pub(super) fn wire(
    main: &AppWindow,
    picker: &QuickConnectWindow,
    store: Rc<RefCell<ConfigStore>>,
    sessions: Rc<VecModel<SessionInfo>>,
) {
    picker.set_is_mac(cfg!(target_os = "macos"));
    picker.set_is_windows(cfg!(windows));
    #[cfg(windows)]
    install_picker_chrome(picker);
    let weak = picker.as_weak();
    picker.on_win_drag(move || drag_native_window(&weak));
    let weak = picker.as_weak();
    picker.on_win_resize(move |dir| resize_native_window(&weak, dir));
    let owner = main.as_weak();
    picker.on_rename_session(move |id, name| {
        owner
            .upgrade()
            .map(|w| w.invoke_rename_saved_session(id, name))
            .unwrap_or_else(|| t("窗口已关闭", "Window closed").into())
    });
    let config = store.clone();
    picker.on_group_empty(move |group| {
        !config.borrow().sessions().iter().any(|s| s.group == group.as_str())
    });
    let owner = main.as_weak();
    let config = store.clone();
    let refresh_picker = Rc::new(move |picker: &QuickConnectWindow, preferred: &str| {
        if owner.upgrade().is_some_and(|main| !main.get_host_search_query().trim().is_empty()) {
            // The main connection list may already be filtered by its own
            // search box. Build the picker from all saved sessions in that case.
            let all = VecModel::default();
            sync_sessions_to_model(&config.borrow(), &all);
            refresh(picker, &all, preferred);
        } else {
            refresh(picker, &sessions, preferred);
        }
    });
    let weak = picker.as_weak();
    let update = refresh_picker.clone();
    picker.on_refresh(move || {
        if let Some(p) = weak.upgrade() {
            update(&p, &selected_id(&p));
        }
    });
    let weak = picker.as_weak();
    let owner = main.as_weak();
    main.on_refresh_quick_connect(move || {
        if let (Some(p), Some(w)) = (weak.upgrade(), owner.upgrade()) {
            if p.window().is_visible() {
                sync_appearance(&w, &p);
                p.invoke_refresh();
            }
        }
    });
    let weak = picker.as_weak();
    let owner = main.as_weak();
    let config = store.clone();
    main.on_open_quick_connect(move || {
        let (Some(p), Some(w)) = (weak.upgrade(), owner.upgrade()) else {
            return;
        };
        if !p.window().is_visible() {
            let prefs = config.borrow().cache.quick_connect.clone();
            sync_appearance(&w, &p);
            p.set_query(SharedString::new());
            p.set_group(prefs.group.clone().into());
            refresh_picker(&p, &prefs.session);
            restore_geometry(&w, &p, &prefs);
        }
        show_picker(&p);
    });
    let config = store.clone();
    let weak = picker.as_weak();
    picker.on_close_window(move || {
        let Some(p) = weak.upgrade() else { return };
        if !p.window().is_visible() {
            return;
        }
        p.invoke_dismiss_menu();
        p.set_rename_id(SharedString::new());
        let pos = p.window().position();
        let size = p.window().size().to_logical(p.window().scale_factor());
        let next = QuickConnectPreferences {
            group: p.get_group().into(),
            session: selected_id(&p).into(),
            position: Some((pos.x, pos.y)),
            size: Some((size.width, size.height)),
        };
        {
            let mut store = config.borrow_mut();
            if next != store.cache.quick_connect {
                store.cache.quick_connect = next;
                if let Err(e) = store.save() {
                    tracing::warn!("save quick connect preferences: {e}");
                }
            }
        }
        let _ = p.hide();
    });
    let weak = picker.as_weak();
    picker.window().on_close_requested(move || {
        if let Some(p) = weak.upgrade() {
            p.invoke_close_window();
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    let owner = main.as_weak();
    let weak = picker.as_weak();
    picker.on_open_session(move |id| {
        if let (Some(p), Some(main)) = (weak.upgrade(), owner.upgrade()) {
            if !p.get_group().is_empty() && !p.get_query().trim().is_empty() {
                if let Some(row) = p.get_rows().iter().find(|r| r.id == id) {
                    p.set_group(row.group);
                }
            }
            p.invoke_close_window();
            main.window().with_winit_window(|w| w.focus_window());
            main.invoke_connect_session(id);
        }
    });
    let return_after_editor = Rc::new(Cell::new(false));
    let pending = return_after_editor.clone();
    let weak = picker.as_weak();
    let owner = main.as_weak();
    main.on_quick_connect_editor_finished(move |cancelled| {
        if pending.replace(false) && cancelled {
            if let (Some(p), Some(w)) = (weak.upgrade(), owner.upgrade()) {
                sync_appearance(&w, &p);
                p.invoke_refresh();
                show_picker(&p);
            }
        }
    });
    let weak = picker.as_weak();
    picker.on_menu_action(move |action, id, group| {
        // Finish dispatching the menu event before hiding its window or
        // replacing its session model. Carry the stable ID across that boundary.
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let Some(p) = weak.upgrade() {
                if p.window().is_visible() {
                    p.invoke_manage(action, id, group);
                }
            }
        });
    });
    let owner = main.as_weak();
    let weak = picker.as_weak();
    picker.on_manage(move |action, id, group| {
        let (Some(main), Some(p)) = (owner.upgrade(), weak.upgrade()) else {
            return;
        };
        match action.as_str() {
            "connect" => p.invoke_open_session(id),
            "copy-address" => {
                if let Some(row) = p.get_rows().iter().find(|row| {
                    row.id == id && !row.builtin && row.serial_detail.is_empty()
                        && !row.host.is_empty()
                }) {
                    main.invoke_copy_text(row.host);
                }
            }
            "duplicate" => main.invoke_duplicate_session(id),
            "delete" => main.invoke_remove_session(id),
            "move" => main.invoke_move_session(id, group),
            "up" | "down" => {
                if main.invoke_reorder_session(id, if action == "up" { -1 } else { 1 }) {
                    main.invoke_reorder_session_end();
                }
            }
            "delete-group" => {
                if !store
                    .borrow()
                    .sessions()
                    .iter()
                    .any(|session| session.group == group.as_str())
                {
                    main.invoke_delete_group(group);
                }
            }
            "new" | "edit" | "edit-group" | "new-group" => {
                p.invoke_close_window();
                main.window().with_winit_window(|w| w.focus_window());
                match action.as_str() {
                    "edit" => {
                        main.invoke_edit_session(id);
                        return_after_editor.set(main.get_dialog_open());
                    }
                    "new" => {
                        main.invoke_new_session_clicked();
                        return_after_editor.set(main.get_dialog_open());
                        if !is_reserved_session_group(group.as_str()) && group != "agents" {
                            main.set_dialog_group(group);
                        }
                    }
                    _ => {
                        main.set_group_dialog_orig(group.clone());
                        main.set_group_dialog_name(group);
                        main.set_group_dialog_error(SharedString::new());
                        main.set_group_dialog_open(true);
                    }
                }
            }
            _ => {}
        }
    });
}

fn sync_appearance(main: &AppWindow, picker: &QuickConnectWindow) {
    picker.set_lang_en(main.get_lang_en());
    picker.set_dark_mode(main.get_dark_mode());
    picker.set_ui_scale(main.get_ui_scale());
    picker.set_ui_font_family(main.get_ui_font_family());
    picker.set_theme_palette_dark(main.get_theme_palette_dark());
    picker.set_theme_palette_light(main.get_theme_palette_light());
    picker.set_pinned(main.get_pinned());
}
