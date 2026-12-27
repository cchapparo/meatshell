use super::super::*;

#[test]
fn confirmed_exit_never_reopens_close_prompt() {
    assert!(should_block_close(false, true));
    assert!(!should_block_close(false, false));
    assert!(!should_block_close(true, true));
    assert!(!should_block_close(true, false));
}

#[test]
fn tray_keeps_last_hidden_window_alive_until_explicit_quit() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{EventLoopProxy, Platform, WindowAdapter};
    use slint::{ComponentHandle, EventLoopError, PlatformError};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone, Default)]
    struct Backend(std::sync::Arc<AtomicBool>);

    impl EventLoopProxy for Backend {
        fn quit_event_loop(&self) -> Result<(), EventLoopError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn invoke_from_event_loop(
            &self,
            event: Box<dyn FnOnce() + Send>,
        ) -> Result<(), EventLoopError> {
            event();
            Ok(())
        }
    }

    impl Platform for Backend {
        fn create_window_adapter(&self) -> Result<std::rc::Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }

        fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
            Some(Box::new(self.clone()))
        }

        fn run_event_loop(&self) -> Result<(), PlatformError> {
            let window = crate::ui::AppWindow::new()?;
            window.show()?;
            window.hide()?;
            assert!(!self.0.load(Ordering::SeqCst), "hiding requested shutdown");
            window.show()?;
            assert!(window.window().is_visible());
            slint::quit_event_loop().unwrap();
            assert!(self.0.load(Ordering::SeqCst));
            Ok(())
        }
    }

    std::thread::spawn(|| {
        slint::platform::set_platform(Box::new(Backend::default())).unwrap();
        crate::app::tray::run_desktop_loop(true).unwrap();
    })
    .join()
    .unwrap();
}
