//! System tray: keeps sessions running while main windows are hidden.
//!
//! Disabled on macOS (#486). `tray-icon` uses muda 0.20 while Slint's winit
//! backend uses muda 0.18 for the default app menu bar; both register an
//! Objective-C class named `MudaMenuItem` with different layouts, and building
//! the tray menu crashed at launch. Without a tray, `available()` stays false
//! and closing a window behaves as before the tray existed. Re-enable once both
//! sides share one muda version.

use super::*;
#[cfg(not(target_os = "macos"))]
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
#[cfg(not(target_os = "macos"))]
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

thread_local! {
    static AVAILABLE: Cell<bool> = const { Cell::new(false) };
}

// Our native tray-icon is invisible to Slint's window count. The tray is
// installed on the first timer tick, so available() is still false at startup.
// Real closes unregister the window and explicitly quit after the last one.
pub(super) fn run_desktop_loop(tray_supported: bool) -> Result<(), slint::PlatformError> {
    if tray_supported {
        slint::run_event_loop_until_quit()
    } else {
        slint::run_event_loop()
    }
}

pub(super) fn available() -> bool {
    AVAILABLE.with(Cell::get)
}

pub(super) fn wire_preference(
    window: &AppWindow,
    store: Rc<RefCell<ConfigStore>>,
    registry: Rc<WindowRegistry<slint::Weak<AppWindow>>>,
) {
    window.set_tray_available(available());
    window.set_close_to_tray(store.borrow().cache.close_to_tray.unwrap_or(true));
    window.on_set_close_to_tray(move |enabled| {
        {
            let mut store = store.borrow_mut();
            let previous = store.cache.close_to_tray.replace(enabled);
            if let Err(error) = store.save() {
                store.cache.close_to_tray = previous;
                tracing::warn!("save close-to-tray preference: {error:#}");
                return;
            }
        }
        registry.for_each(|weak| {
            if let Some(window) = weak.upgrade() {
                window.set_close_to_tray(enabled);
            }
        });
    });
}

pub(super) fn should_hide(window: &AppWindow) -> bool {
    window.get_tray_available() && window.get_close_to_tray()
}

pub(super) fn clear() {
    AVAILABLE.with(|state| state.set(false));
}

#[cfg(not(target_os = "macos"))]
struct TrayController {
    _icon: TrayIcon,
    open: MenuId,
    new_window: MenuId,
    quit: MenuId,
}

#[cfg(not(target_os = "macos"))]
fn create() -> anyhow::Result<TrayController> {
    let image = image::load_from_memory(include_bytes!("../../assets/icon@512.png"))?.into_rgba8();
    let small = image::imageops::resize(&image, 32, 32, image::imageops::FilterType::Lanczos3);
    let icon = tray_icon::Icon::from_rgba(small.into_raw(), 32, 32)?;
    let open = MenuItem::new(t("打开主窗口", "Open Window"), true, None);
    let new_window = MenuItem::new(t("新建窗口", "New Window"), true, None);
    let quit = MenuItem::new(t("退出", "Quit"), true, None);
    let menu = Menu::with_items(&[&open, &new_window, &quit])?;
    let ids = (
        open.id().clone(),
        new_window.id().clone(),
        quit.id().clone(),
    );
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip("MeatShell")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    Ok(TrayController {
        _icon: tray,
        open: ids.0,
        new_window: ids.1,
        quit: ids.2,
    })
}

#[cfg(not(target_os = "macos"))]
fn restore_window(core: &Rc<AppCore>) {
    let windows: Vec<_> = core
        .window_states
        .borrow()
        .values()
        .map(|state| state.main_win.clone())
        .collect();
    for window in &windows {
        if !window.window().is_visible() {
            if let Err(error) = window.show() {
                tracing::warn!("failed to restore window from tray: {error}");
            }
        }
    }
    if let Some(weak) = core.registry.newest() {
        if let Some(window) = weak.upgrade() {
            raise_to_front(&window);
            return;
        }
    }
    if let Err(error) = open_window(core.clone(), false, None) {
        tracing::warn!("failed to open window from tray: {error:#}");
    }
}

#[cfg(not(target_os = "macos"))]
fn quit(core: &Rc<AppCore>) {
    let windows: Vec<_> = core
        .window_states
        .borrow()
        .values()
        .map(|state| state.main_win.clone())
        .collect();
    if windows.is_empty() {
        let _ = slint::quit_event_loop();
    }
    for window in windows {
        window.invoke_confirm_close_yes();
    }
}

pub(super) fn hide_window(core: &Rc<AppCore>, window_id: u64, window: &AppWindow) {
    let state = core.window_states.borrow().get(&window_id).cloned();
    if let Some(state) = state {
        if state.picker.window().is_visible() {
            state.picker.invoke_close_window();
        }
        let _ = state.proc_win.hide();
        let _ = state.sys_win.hide();
        let _ = state.editor_win.hide();
    }
    window.set_process_window_open(false);
    window.set_system_info_window_open(false);
    // A docked editor (#494) stays open with its unsaved edits while the
    // window sits in the tray; only the detached windows are hidden.
    let _ = window.hide();
}

/// macOS has no tray (see the module docs); the returned timer never runs.
#[cfg(target_os = "macos")]
pub(super) fn install(_core: Rc<AppCore>) -> slint::Timer {
    slint::Timer::default()
}

/// Poll on Slint's thread, where the Windows tray implementation and
/// application windows are both owned. The first tick runs inside the event loop.
#[cfg(not(target_os = "macos"))]
pub(super) fn install(core: Rc<AppCore>) -> slint::Timer {
    let timer = slint::Timer::default();
    let mut tray: Option<TrayController> = None;
    let mut attempted = false;
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(100),
        move || {
            if !attempted {
                attempted = true;
                match create() {
                    Ok(value) => {
                        tray = Some(value);
                        AVAILABLE.with(|state| state.set(true));
                        // The first window is created before the tray timer runs.
                        core.registry.for_each(|weak| {
                            if let Some(window) = weak.upgrade() {
                                window.set_tray_available(true);
                            }
                        });
                    }
                    Err(error) => tracing::warn!("system tray unavailable: {error:#}"),
                }
            }
            let Some(tray) = tray.as_ref() else {
                return;
            };
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if event.id == tray.open {
                    restore_window(&core);
                } else if event.id == tray.new_window {
                    if let Err(error) = open_window(core.clone(), true, None) {
                        tracing::warn!("failed to create window from tray: {error:#}");
                    }
                } else if event.id == tray.quit {
                    quit(&core);
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    restore_window(&core);
                }
            }
        },
    );
    timer
}
