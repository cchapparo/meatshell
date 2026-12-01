use super::*;

mod network;

#[test]
fn marks_owner_and_preserves_source_tab() {
    let input = vec![
        ProcInfo {
            rss_kib: None,
            pid: 10,
            user: "alice".into(),
            cpu: 1.0,
            mem: 2.0,
            command: "own".into(),
        },
        ProcInfo {
            rss_kib: None,
            pid: 11,
            user: "root".into(),
            cpu: 3.0,
            mem: 4.0,
            command: "other".into(),
        },
    ];
    let rows = proc_rows(&input, "alice", "term-a");
    assert!(rows[0].own_process);
    assert!(!rows[1].own_process);
    assert!(rows.iter().all(|row| row.tab_id.as_str() == "term-a"));
}

#[test]
fn privilege_rules_match_effective_login_user() {
    assert!(!process_needs_root("alice", "alice"));
    assert!(process_needs_root("alice", "root"));
    assert!(process_needs_root("alice", "bob"));
    assert!(!process_needs_root("root", "root"));
    assert!(!process_needs_root("root", "alice"));
}

#[test]
fn sidebar_ranking_preserves_multicore_load_and_absolute_percentages() {
    let input: Vec<_> = (0..7)
        .map(|i| ProcInfo {
            rss_kib: None,
            pid: i + 1,
            user: "root".into(),
            cpu: [200.0, 400.0, 0.1, 5.0, 0.0, 1.0, 2.0][i as usize],
            mem: [0.6, 1.3, 80.0, 0.0, 0.0, 0.2, 0.3][i as usize],
            command: format!("/usr/bin/process{i} --full-args"),
        })
        .collect();
    let cpu = top_process_rows(&input, "root", "one", "cpu");
    assert_eq!(cpu.len(), 4);
    assert_eq!(cpu[0].pid, "2");
    assert_eq!(cpu[1].pid, "1");
    assert_eq!(cpu[0].cpu, "400.0");
    assert_eq!(cpu[0].cpu_frac, 1.0);
    assert_eq!(cpu[1].cpu_frac, 1.0);
    assert_eq!(cpu[0].command, "process1");
    let mem = top_process_rows(&input, "root", "two", "mem");
    assert_eq!(mem[0].pid, "3");
    assert_eq!(mem[0].mem, "80.0%");
    assert_eq!(mem[0].mem_frac, 0.8);
    assert!(mem.iter().all(|p| p.tab_id == "two"));
    let full = proc_rows(&input, "root", "one");
    assert_eq!(full.len(), 7);
    assert_eq!(full[0].command, "/usr/bin/process0 --full-args");
    assert_eq!(full[0].mem_frac, 0.006);
}

#[test]
fn sidebar_ranking_handles_idle_and_invalid_metrics_without_nan_bars() {
    let input = vec![
        ProcInfo {
            rss_kib: None,
            pid: 7,
            user: "root".into(),
            cpu: f32::NAN,
            mem: 0.0,
            command: "[kdamond.0]".into(),
        },
        ProcInfo {
            rss_kib: None,
            pid: 2,
            user: "root".into(),
            cpu: 0.0,
            mem: f32::INFINITY,
            command: "idle".into(),
        },
    ];
    for key in ["cpu", "mem"] {
        let rows = top_process_rows(&input, "root", "one", key);
        assert_eq!(rows[0].pid, "2");
        assert!(rows.iter().all(|r| r.cpu_frac == 0.0 && r.mem_frac == 0.0));
    }
    assert!(top_process_rows(&[], "root", "one", "cpu").is_empty());
}

#[test]
fn sidebar_resource_rows_stay_compact_when_local_or_remote_panel_grows() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};

    struct Backend(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for Backend {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    std::thread::spawn(|| {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Backend(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.set_ui_font_family(resolve_ui_font_family());
        slint::select_bundled_translation("zh").unwrap();
        ui.set_cpu_percent(0.18);
        ui.set_mem_percent(0.24);
        ui.set_swap_percent(0.0);
        ui.set_mem_detail(format_mem(3789, 15974).into());
        ui.set_swap_detail(format_mem(0, 1024).into());
        ui.show().unwrap();

        for dark in [false, true] {
            ui.set_dark_mode(dark);
            let (border, cpu, memory, empty) = if dark {
                ([67,116,81], [53,101,68], [118,80,53], [27,29,35])
            } else {
                ([148,195,148], [173,220,173], [253,210,174], [251,251,251])
            };
            for remote in [false, true] {
                ui.set_resource_title(
                    if remote {
                        "Server resources"
                    } else {
                        "Local resources"
                    }
                    .into(),
                );
                ui.set_proc_available(remote);
                ui.set_system_info_available(remote);
                let mut previous_positions = None;
                for height in [700, 1200] {
                    ui.set_dock_panels(ModelRc::new(VecModel::from(vec![
                        crate::ui::PanelGeomInfo {
                            kind: "sidebar".into(),
                            edge: "left".into(),
                            x: 0.0,
                            y: 0.0,
                            w: 272.0,
                            h: height as f32,
                        },
                    ])));
                    window.set_size(slint::PhysicalSize::new(1200, height));
                    let mut pixels = vec![slint::Rgb8Pixel::default(); 1200 * height as usize];
                    for _ in 0..4 {
                        slint::platform::update_timers_and_animations();
                        window.request_redraw();
                        window.draw_if_needed(|r| {
                            r.render(&mut pixels, 1200);
                        });
                    }
                    if let Ok(dir) = std::env::var("MEATSHELL_SIDEBAR_SCREENSHOTS") {
                        let raw: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                        image::save_buffer(
                            std::path::Path::new(&dir)
                                .join(format!("compact-{remote}-{dark}-{height}.png")),
                            &raw,
                            1200,
                            height,
                            image::ColorType::Rgb8,
                        )
                        .unwrap();
                    }
                    let rgb = |x: usize, y: usize| {
                        let p = pixels[y * 1200 + x];
                        [p.r, p.g, p.b]
                    };
                    // The disk table spans the same content column as the charts.
                    if !dark {
                        let disk_top = (200..height as usize)
                            .find(|&y| rgb(12, y) == [220; 3] && rgb(255, y) == [220; 3])
                            .expect("disk table with equal 12px side margins");
                        for x in (0..12).chain(256..268) {
                            assert_eq!(rgb(x, disk_top), [255; 3], "sidebar gutter at {x}");
                        }
                    }
                    let y = (0..200).find(|&y| rgb(58, y) == border).expect("CPU frame");
                    let positions = [y, y + 25, y + 50];
                    for (row, ink, fraction) in [
                        (y, cpu, ui.get_cpu_percent()),
                        (y + 25, memory, ui.get_mem_percent()),
                        (y + 50, empty, ui.get_swap_percent()),
                    ] {
                        let filled = (200.0 * f64::from(fraction)).floor() as usize;
                        // Test across the track above the text baseline.
                        let count = (56..254).filter(|&x| rgb(x, row + 1) == ink).count();
                        if filled == 0 {
                            assert_eq!(count, 198, "zero swap should have an empty track");
                        } else {
                            assert_eq!(count, filled-1, "fill width should follow its fraction");
                        }
                        assert_ne!(rgb(253, row), empty);
                        assert_eq!(rgb(253, row + 17), empty);
                        assert_eq!(rgb(253, row + 18), rgb(253, row), "19px square frame");
                    }
                    assert!(
                        positions[0] < 205,
                        "CPU bar is too far below its heading: {positions:?}"
                    );
                    if let Some(previous) = &previous_positions {
                        assert_eq!(
                            &positions, previous,
                            "a taller window must not spread out the resource rows"
                        );
                    }
                    previous_positions = Some(positions);
                }
            }
        }
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn sidebar_process_summary_tracks_sort_session_disconnect_and_live_updates() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::WindowEvent;
    struct Backend(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for Backend {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    std::thread::spawn(|| {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Backend(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.set_ui_font_family(resolve_ui_font_family());
        ui.set_dark_mode(false);
        ui.set_sidebar_width(320.0);
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());
        let dock_panel = |edge: &str| {
            let (x, y, w, h) = match edge {
                "right" => (880.0, 0.0, 320.0, 862.0),
                "top" => (0.0, 0.0, 1200.0, 240.0),
                "bottom" => (0.0, 622.0, 1200.0, 240.0),
                _ => (0.0, 0.0, 320.0, 862.0),
            };
            ui.set_sidebar_dock(edge.into());
            ui.set_dock_panels(ModelRc::new(VecModel::from(vec![
                crate::ui::PanelGeomInfo {
                    kind: "sidebar".into(),
                    edge: edge.into(),
                    x,
                    y,
                    w,
                    h,
                },
            ])));
        };
        dock_panel("left");
        ui.set_active_tab_id("one".into());
        let input = [
            (1, 7.4, 0.6, "/usr/bin/clouddrive --serve"),
            (2, 3.0, 1.3, "/usr/bin/dockerd"),
            (3, 1.7, 0.3, "/usr/bin/containerd"),
            (4, 1.4, 0.0, "[kdamond.0]"),
            (5, 0.1, 4.0, "/usr/bin/memory-hog"),
        ]
        .map(|(pid, cpu, mem, command)| ProcInfo {
            rss_kib: None,
            pid,
            cpu,
            mem,
            command: command.into(),
            user: "root".into(),
        })
        .to_vec();
        let statuses: crate::resource::TabStatuses = Arc::new(Mutex::new(HashMap::from([
            (
                "one".into(),
                crate::resource::TabStatus {
                    state: 1,
                    host: "root@demo".into(),
                    user: "root".into(),
                    cpu: 0.05,
                    mem_used_kib: 3_500_000,
                    mem_total_kib: 7_800_000,
                    swap_used_kib: 1_700_000,
                    swap_total_kib: 4_000_000,
                    procs: input,
                    disks: vec![("/".into(), 16_400_000_000, 31_100_000_000)],
                    ..Default::default()
                },
            ),
            (
                "two".into(),
                crate::resource::TabStatus {
                    state: 1,
                    user: "alice".into(),
                    procs: vec![ProcInfo {
                        rss_kib: None,
                        pid: 99,
                        cpu: 1.0,
                        mem: 2.0,
                        user: "alice".into(),
                        command: "other-server".into(),
                    }],
                    ..Default::default()
                },
            ),
        ])));
        let local = Arc::new(Mutex::new(crate::resource::SystemSnapshot::default()));
        let net = Arc::new(Mutex::new(vec![NetworkSample::default(); NET_HISTORY_LEN]));
        let full = Rc::new(VecModel::<ProcRow>::default());
        ui.set_proc_list(ModelRc::new(full.clone()));
        crate::app::sidebar::wire_top_process_sort(&ui, statuses.clone());
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &net);
        assert!(!ui.get_process_window_open());
        assert_eq!(
            ui.get_top_procs().row_data(0).unwrap().command,
            "clouddrive"
        );
        assert_eq!(full.row_count(), 0);
        ui.invoke_sort_top_procs("mem".into());
        assert_eq!(
            ui.get_top_procs().row_data(0).unwrap().command,
            "memory-hog"
        );
        ui.invoke_sort_top_procs("invalid".into());
        assert_eq!(ui.get_top_proc_sort(), "mem");
        ui.invoke_sort_top_procs("cpu".into());
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(1200, 900));
        let render = || {
            let mut pixels = vec![slint::Rgb8Pixel::default(); 1200 * 900];
            for _ in 0..4 {
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                window.draw_if_needed(|r| {
                    r.render(&mut pixels, 1200);
                });
            }
            pixels
        };
        let save = |suffix: &str| {
            if let Ok(dir) = std::env::var("MEATSHELL_SIDEBAR_SCREENSHOTS") {
                let pixels = render();
                let raw: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                image::save_buffer(
                    std::path::Path::new(&dir).join(format!("sidebar-{suffix}.png")),
                    &raw,
                    1200,
                    900,
                    image::ColorType::Rgb8,
                )
                .unwrap();
            }
        };
        render();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: slint::platform::PointerEventButton::Left,
            });
            window.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: slint::platform::PointerEventButton::Left,
            });
        };
        click(50.0, 274.0);
        render();
        assert_eq!(ui.get_top_proc_sort(), "mem");
        assert_eq!(
            ui.get_top_procs().row_data(0).unwrap().command,
            "memory-hog"
        );
        click(110.0, 274.0);
        render();
        assert_eq!(ui.get_top_proc_sort(), "cpu");
        assert_eq!(
            ui.get_top_procs().row_data(0).unwrap().command,
            "clouddrive"
        );
        save("light");
        ui.set_dark_mode(true);
        render();
        save("dark");
        ui.set_dark_mode(false);
        for dock in ["right", "top", "bottom", "left"] {
            dock_panel(dock);
            render();
            save(dock);
        }
        ui.set_process_window_open(true);
        statuses.lock().unwrap().get_mut("one").unwrap().procs[2].cpu = 500.0;
        crate::app::sidebar::refresh_process_model(&ui, &statuses);
        assert_eq!(
            ui.get_top_procs().row_data(0).unwrap().command,
            "containerd"
        );
        assert_eq!(full.row_count(), 5);
        assert_eq!(
            full.row_data(0).unwrap().command,
            "/usr/bin/clouddrive --serve"
        );
        ui.set_active_tab_id("two".into());
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &net);
        assert_eq!(ui.get_top_procs().row_count(), 1);
        assert_eq!(ui.get_top_procs().row_data(0).unwrap().pid, "99");
        statuses.lock().unwrap().get_mut("two").unwrap().state = 2;
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &net);
        assert_eq!(ui.get_top_procs().row_count(), 0);
        assert_eq!(full.row_count(), 0);
        ui.set_active_tab_id("welcome".into());
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &net);
        assert_eq!(ui.get_top_procs().row_count(), 0);
        ui.set_active_tab_id("one".into());
        statuses.lock().unwrap().get_mut("one").unwrap().is_local = true;
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &net);
        assert_eq!(ui.get_top_procs().row_count(), 0);
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}
