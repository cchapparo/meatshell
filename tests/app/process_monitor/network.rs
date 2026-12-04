use super::*;

#[test]
fn network_history_follows_selected_interface_and_resets_on_fallback() {
    let mut st = TabStatus {
        net: vec![("eth0".into(), 100, 300), ("eth1".into(), 900, 20)],
        ..Default::default()
    };
    record_network_history(&mut st);
    assert_eq!(st.net_hist_iface, "eth0");
    assert_eq!((st.net_hist[NET_HISTORY_LEN-1].rx, st.net_hist[NET_HISTORY_LEN-1].tx), (100, 300));
    st.selected_iface = "eth1".into();
    record_network_history(&mut st);
    assert!(st.net_hist[..NET_HISTORY_LEN-1].iter().all(|s| s.at.is_none()));
    assert_eq!((st.net_hist[NET_HISTORY_LEN-1].rx, st.net_hist[NET_HISTORY_LEN-1].tx), (900, 20));
    record_network_history(&mut st);
    assert!(st.net_hist[NET_HISTORY_LEN-2].at.is_some());
    st.net.retain(|(name, _, _)| name != "eth1");
    record_network_history(&mut st);
    assert_eq!(st.net_hist_iface, "eth0");
    assert!(st.net_hist[..NET_HISTORY_LEN-1].iter().all(|s| s.at.is_none()));
    assert_eq!((st.net_hist[NET_HISTORY_LEN-1].rx, st.net_hist[NET_HISTORY_LEN-1].tx), (100, 300));
}

#[test]
fn network_history_preserves_direction_ratio_time_and_zero_samples() {
    let at = chrono::Local::now();
    let input = vec![
        NetworkSample::default(),
        NetworkSample {
            rx: 100,
            tx: 300,
            at: Some(at),
        },
        NetworkSample {
            rx: 400,
            tx: 0,
            at: Some(at),
        },
        NetworkSample {
            rx: 0,
            tx: 200,
            at: Some(at),
        },
    ];
    let graph = network_model(&input);
    assert_eq!(
        (
            graph.maximum.as_str(),
            graph.middle.as_str(),
            graph.lower.as_str()
        ),
        ("400", "266.7", "133.3")
    );
    let model = graph.points;
    assert!(!model.row_data(0).unwrap().valid);
    let p = model.row_data(1).unwrap();
    assert_eq!((p.download, p.upload), (0.25, 0.75));
    assert_eq!(
        (
            p.down_text.as_str(),
            p.up_text.as_str(),
            p.total_text.as_str()
        ),
        ("100 B/s", "300 B/s", "400 B/s")
    );
    assert_eq!(p.sampled_at.as_str(), at.format("%H:%M:%S").to_string());
    assert_eq!(model.row_data(2).unwrap().upload, 0.0);
    assert_eq!(model.row_data(3).unwrap().download, 0.0);
    assert_eq!(model.row_data(3).unwrap().upload, 0.5);
    let empty = network_model(&[]).points;
    assert_eq!(empty.row_count(), 0);
    let huge = network_model(&[NetworkSample {
        rx: u64::MAX,
        tx: u64::MAX,
        at: Some(at),
    }])
    .points;
    let p = huge.row_data(0).unwrap();
    assert_eq!(p.download, p.upload);
    assert!(p.download.max(p.upload) <= 1.0);
    let mut ring = vec![];
    for i in 0..NET_HISTORY_LEN + 2 {
        push_ring(
            &mut ring,
            NetworkSample {
                rx: i as u64,
                tx: i as u64 * 3,
                at: Some(at),
            },
        );
    }
    assert_eq!(ring.len(), NET_HISTORY_LEN);
    assert_eq!((ring[0].rx, ring[0].tx), (2, 6));
    let model = network_model(&ring).points;
    assert!(model.iter().all(|p| p.upload.is_finite()
        && p.download.is_finite()
        && p.upload.max(p.download) <= 1.0));
    let demo = network_model(&[NetworkSample {
        tx: (38.1 * 1048576.0) as u64,
        rx: (30.6 * 1048576.0) as u64,
        at: Some(at),
    }]);
    assert_eq!(
        (
            demo.maximum.as_str(),
            demo.middle.as_str(),
            demo.lower.as_str()
        ),
        ("38.1M", "25.4M", "12.7M")
    );
    let point = demo.points.row_data(0).unwrap();
    assert!((point.upload * 38.1 - 38.1).abs() < 0.0001);
    assert!((point.download * 38.1 - 30.6).abs() < 0.0001);
    for cadence in [1, 2, 5] {
        let input: Vec<_> = (0..60)
            .map(|i| NetworkSample {
                at: Some(at + chrono::Duration::seconds(i * cadence)),
                ..Default::default()
            })
            .collect();
        assert!(network_model(&input)
            .span
            .starts_with(&(cadence * 60).to_string()));
    }
}

#[test]
fn network_graph_renders_both_directions_at_reference_size_and_inspects_real_samples() {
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
        ui.set_dock_panels(ModelRc::new(VecModel::from(vec![
            crate::ui::PanelGeomInfo {
                kind: "sidebar".into(),
                edge: "left".into(),
                x: 0.0,
                y: 0.0,
                w: 228.0,
                h: 862.0,
            },
        ])));
        ui.set_active_tab_id("server".into());
        let at = chrono::Local::now();
        // Equal blocks of samples per case: download leads, upload leads, equal, download only,
        // idle, upload only. Both plots use the same fixture.
        let rates = [(375, 125), (125, 375), (250, 250), (500, 0), (0, 0), (0, 375)];
        let samples: Vec<_> = (0..NET_HISTORY_LEN)
            .map(|i| {
                let (rx, tx) = rates[i * rates.len() / NET_HISTORY_LEN];
                NetworkSample { rx, tx, at: Some(at - chrono::Duration::seconds((NET_HISTORY_LEN - 1 - i) as i64)) }
            })
            .collect();
        let local = Arc::new(Mutex::new(crate::resource::SystemSnapshot {
            net_rx_per_sec: 125,
            net_tx_per_sec: 375,
            ..Default::default()
        }));
        let history = Arc::new(Mutex::new(samples.clone()));
        let statuses = Arc::new(Mutex::new(HashMap::from([(
            "server".into(),
            TabStatus {
                state: 1,
                host: "root@demo".into(),
                net: vec![("eth0".into(), 125, 375)],
                net_hist: samples,
                ..Default::default()
            },
        )])));
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &history);
        assert_eq!(
            ui.get_net_top_history()
                .points
                .row_data(0)
                .unwrap()
                .down_text,
            "375 B/s"
        );
        assert_eq!(
            ui.get_net_top_history()
                .points
                .row_data(NET_HISTORY_LEN-1)
                .unwrap()
                .up_text,
            "375 B/s"
        );
        assert_eq!(ui.get_net_bot_history().points.row_count(), NET_HISTORY_LEN);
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
        let save = |pixels: &[slint::Rgb8Pixel], name: &str| {
            if let Ok(dir) = std::env::var("MEATSHELL_SIDEBAR_SCREENSHOTS") {
                let raw: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                image::save_buffer(
                    std::path::Path::new(&dir).join(format!("network-{name}.png")),
                    &raw,
                    1200,
                    900,
                    image::ColorType::Rgb8,
                )
                .unwrap();
            }
        };
        for dark in [false, true] {
            ui.set_dark_mode(dark);
            let pixels = render();
            save(&pixels, if dark { "dark" } else { "light" });
            let (orange, green) = if dark {
                ([217, 155, 118], [146, 173, 118])
            } else {
                ([253, 206, 182], [190, 212, 190])
            };
            let rows = |x: usize, color: [u8; 3]| -> Vec<usize> {
                (0..900)
                    .filter(|y| {
                        let p = pixels[y * 1200 + x];
                        [p.r, p.g, p.b] == color
                    })
                    .collect()
            };
            let brown = if dark { [183,155,112] } else { [189,176,137] };
            // 204px graph, 38px scale gutter, 165px data area, 1px right rule.
            // Sample away from the 5px grid to measure the two graphs independently of its ink.
            for (group, (common, up, down)) in [(14,0,28), (14,28,0), (28,0,0), (0,0,56), (0,0,0), (0,42,0)].into_iter().enumerate() {
                let x = [60, 90, 115, 145, 170, 200][group];
                assert_eq!((rows(x, brown).len(), rows(x, orange).len(), rows(x, green).len()),
                    (2 * common, 2 * up, 2 * down), "wrong bar heights for group {group}");
            }
            let top = rows(145, green)[0];
            if !dark {
                for (dx, dy, expected) in [
                    (0, 2, [193, 193, 193]),
                    (1, 2, [255, 255, 255]),
                    (0, 20, [193, 193, 193]),
                    (0, 39, [193, 193, 193]),
                    (1, 56, [182, 206, 214]),
                    (50, 10, [210, 225, 230]),
                ] {
                    let p = pixels[(top + dy) * 1200 + 163 + dx];
                    assert_eq!(
                        [p.r, p.g, p.b],
                        expected,
                        "reference grid/border pixel {dx},{dy}"
                    );
                }
            }
            if !dark {
                // A fixed-width axis used to elide all three unit suffixes.
                let original = ui.get_net_top_history();
                let mut history = original.clone();
                let mut with_suffix = |suffix: &str| {
                    history.maximum = format!("338.7{suffix}").into();
                    history.middle = format!("225.8{suffix}").into();
                    history.lower = format!("112.9{suffix}").into();
                    ui.set_net_top_history(history.clone());
                    render()
                };
                let kib = with_suffix("K");
                let mib = with_suffix("M");
                save(&kib, "axis-labels");
                for row in 0..3 {
                    let y = top + row * 56 / 3;
                    assert!((y..y + 18).any(|y| (10..80).any(|x| {
                        let ink = |p: slint::Rgb8Pixel| p.r < 100 && p.g < 100 && p.b < 100;
                        ink(kib[y * 1200 + x]) != ink(mib[y * 1200 + x])
                    })), "axis row {row} must visibly distinguish K from M");
                }
                ui.set_net_top_history(original);
            }
            window.dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(80.0, top as f32 + 25.0),
            });
            let inspected = render();
            save(&inspected, if dark { "hover-dark" } else { "hover-light" });
            assert!(
                pixels != inspected,
                "hover must inspect a sample and show its tooltip; graph top {top}"
            );
            window.dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(500.0, 600.0),
            });
            assert!(render() == pixels, "leaving the plot restores live values");
        }
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        window.set_size(slint::PhysicalSize::new(2400, 1800));
        let mut retina = vec![slint::Rgb8Pixel::default(); 2400 * 1800];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut retina, 2400);
        });
        let green_height = (0..1800)
            .filter(|y| {
                let p = retina[y * 2400 + 290];
                [p.r, p.g, p.b] == [146, 173, 118]
            })
            .count();
        assert_eq!(green_height, 2 * 56 * 2);
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
        window.set_size(slint::PhysicalSize::new(1200, 900));
        ui.set_active_tab_id("welcome".into());
        crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &history);
        assert_eq!(
            ui.get_net_top_history()
                .points
                .row_data(0)
                .unwrap()
                .down_text,
            ui.get_net_bot_history()
                .points
                .row_data(0)
                .unwrap()
                .down_text
        );
        if std::env::var_os("MEATSHELL_SIDEBAR_SCREENSHOTS").is_some() {
            // Render a realistic, asymmetric trace for visual review using the
            // same production models, including byte units and actual timing.
            // Replay the twelve visible reference columns using their measured
            // heights (upload, download), leaving the pre-connection area blank.
            let mut demo = vec![NetworkSample::default(); NET_HISTORY_LEN];
            let trace = [(41,38),(48,41),(41,43),(45,48),(51,59),(54,55),
                         (45,41),(60,68),(61,63),(59,53),(44,41),(43,40)];
            for (i,(up,down)) in trace.into_iter().enumerate() {
                let bytes = |h| (h as f64 / 68.0 * 72.1 * 1048576.0) as u64;
                demo[NET_HISTORY_LEN - trace.len() + i] = NetworkSample {
                    tx: bytes(up), rx: bytes(down), at: Some(at),
                };
            }
            *history.lock().unwrap() = demo
                .iter()
                .map(|p| NetworkSample {
                    tx: (p.tx as f64 * 0.8 / 38.1) as u64,
                    rx: (p.rx as f64 * 6.4 / 30.6) as u64,
                    at: p.at,
                })
                .collect();
            let mut st = statuses.lock().unwrap();
            let server = st.get_mut("server").unwrap();
            server.net = vec![("enp6s18".into(), (45.3 * 1048576.0) as u64, (47.3 * 1048576.0) as u64)];
            server.net_hist = demo;
            server.host = "root@192.0.2.56".into();
            server.uptime = Some(29 * 86400);
            server.load = Some([0.87, 1.11, 1.1]);
            server.cpu = 0.18;
            server.mem_total_kib = 15_974 * 1024;
            server.mem_used_kib = 3_789 * 1024;
            server.swap_total_kib = 1_048_576;
            server.procs = [
                ("v2node-rs", 48.8, 938.1),
                ("nginx", 19.3, 287.5),
                ("v2node", 5.0, 96.7),
                ("wireproxy", 4.3, 631.5),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, cpu, mib))| ProcInfo {
                pid: i as u32 + 1,
                user: "root".into(),
                command: name.into(),
                cpu,
                mem: mib / 159.74,
                rss_kib: Some((mib * 1024.0) as u64),
            })
            .collect();
            server.disks = [
                ("/dev", 7987, 7987),
                ("/run", 1638, 1638),
                ("/", 7782, 19968),
                ("/dev/shm", 7987, 7987),
                ("/run/lock", 5, 5),
                ("/boot/efi", 111, 124),
                ("/var/lib/docker/rootfs/example", 7782, 19968),
                ("/run/user/0", 1638, 1638),
            ]
            .into_iter()
            .map(|(p, free, total)| (p.into(), free * 1048576, total * 1048576))
            .collect();
            slint::select_bundled_translation("zh").unwrap();
            drop(st);
            let mut snap = local.lock().unwrap();
            snap.net_tx_per_sec = (0.8 * 1048576.0) as u64;
            snap.net_rx_per_sec = (6.4 * 1048576.0) as u64;
            drop(snap);
            ui.set_active_tab_id("server".into());
            crate::app::sidebar::refresh_sidebar(&ui, &statuses, &local, &history);
            ui.set_dark_mode(false);
            save(&render(), "finalshell-demo-light");
            ui.set_dark_mode(true);
            save(&render(), "finalshell-demo-dark");
        }
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}
