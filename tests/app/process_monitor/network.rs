use super::*;

#[test]
fn network_history_follows_selected_interface_and_resets_on_fallback() {
    let mut st = TabStatus {
        net: vec![("eth0".into(), 100, 300), ("eth1".into(), 900, 20)],
        ..Default::default()
    };
    record_network_history(&mut st);
    assert_eq!(st.net_hist_iface, "eth0");
    assert_eq!((st.net_hist[59].rx, st.net_hist[59].tx), (100, 300));
    st.selected_iface = "eth1".into();
    record_network_history(&mut st);
    assert!(st.net_hist[..59].iter().all(|s| s.at.is_none()));
    assert_eq!((st.net_hist[59].rx, st.net_hist[59].tx), (900, 20));
    record_network_history(&mut st);
    assert!(st.net_hist[58].at.is_some());
    st.net.retain(|(name, _, _)| name != "eth1");
    record_network_history(&mut st);
    assert_eq!(st.net_hist_iface, "eth0");
    assert!(st.net_hist[..59].iter().all(|s| s.at.is_none()));
    assert_eq!((st.net_hist[59].rx, st.net_hist[59].tx), (100, 300));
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
            graph.unit.as_str()
        ),
        ("500", "250", "B/s")
    );
    let model = graph.points;
    assert!(!model.row_data(0).unwrap().valid);
    let p = model.row_data(1).unwrap();
    assert_eq!((p.download, p.upload), (0.2, 0.6));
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
    assert_eq!(model.row_data(3).unwrap().upload, 0.4);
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
            demo.unit.as_str()
        ),
        ("50", "25", "MB/s")
    );
    let point = demo.points.row_data(0).unwrap();
    assert!((point.upload * 50.0 - 38.1).abs() < 0.0001);
    assert!((point.download * 50.0 - 30.6).abs() < 0.0001);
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
fn network_graph_renders_both_directions_at_48px_and_inspects_real_samples() {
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
                w: 320.0,
                h: 862.0,
            },
        ])));
        ui.set_active_tab_id("server".into());
        let at = chrono::Local::now();
        // Ten samples per case: download leads, upload leads, equal, download only,
        // idle, upload only. Both plots use the same fixture.
        let rates = [(375, 125), (125, 375), (250, 250), (500, 0), (0, 0), (0, 375)];
        let samples: Vec<_> = (0..NET_HISTORY_LEN)
            .map(|i| {
                let (rx, tx) = rates[i / 10];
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
                .row_data(59)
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
                ([242, 185, 155], [166, 184, 135])
            };
            let rows = |x: usize, color: [u8; 3]| -> Vec<usize> {
                (0..900)
                    .filter(|y| {
                        let p = pixels[y * 1200 + x];
                        [p.r, p.g, p.b] == color
                    })
                    .collect()
            };
            let brown = if dark { [183,155,112] } else { [200,174,132] };
            // Count pixels in both 48px graphs. Each tuple is (overlap, upload excess, download excess).
            for (group, (common, up, down)) in [(12,0,24), (12,24,0), (24,0,0), (0,0,48), (0,0,0), (0,36,0)].into_iter().enumerate() {
                let x = 52 + ((group * 10 + 5) as f64 * 249.0 / 60.0).round() as usize;
                assert_eq!((rows(x, brown).len(), rows(x, orange).len(), rows(x, green).len()),
                    (2 * common, 2 * up, 2 * down), "wrong bar heights for group {group}");
            }
            let top = rows(52 + (35.0_f64 * 249.0 / 60.0).round() as usize, green)[0];
            assert_eq!(rows(52, brown).first().copied(), Some(top + 36));
            let speed_ink = if dark { [239,176,140] } else { [170,75,24] };
            let last_speed_row = (top.saturating_sub(40)..top).filter(|y| {
                (20..150).any(|x| {
                    let p=pixels[y*1200+x];
                    [p.r,p.g,p.b].into_iter().zip(speed_ink).all(|(a,b)| a.abs_diff(b) <= 20)
                })
            }).last().expect("upload readout should be visible above the chart");
            assert!(top-last_speed_row >= 10, "speed row must be separated from the upper axis tick");
            // Every separator has the same 60% background coverage, including
            // cells whose widths round differently in this 249px / 60 layout.
            let background = if dark { [27,29,35] } else { [245,245,247] };
            for i in 0..NET_HISTORY_LEN {
                let edge = (51.0 + ((i + 1) as f64 * 249.0 / NET_HISTORY_LEN as f64).round()) as usize - 1;
                let color = [brown, brown, brown, green, background, orange][i / 10];
                let pixel = pixels[(top + 42) * 1200 + edge];
                for (value, (color, bg)) in [pixel.r,pixel.g,pixel.b].into_iter().zip(color.into_iter().zip(background)) {
                    let expected = color as f32 * 0.4 + bg as f32 * 0.6;
                    assert!((value as f32 - expected).abs() <= 2.0,
                        "separator {i} must retain 0.6px visual coverage, got {value}, expected {expected}");
                }
            }
            window.dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(90.0, top as f32 + 30.0),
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
        // Retina uses two physical pixels for each logical pixel. The same
        // 0.6px coverage should remain visible at every separator there too.
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        window.set_size(slint::PhysicalSize::new(2400, 1800));
        let mut retina = vec![slint::Rgb8Pixel::default(); 2400 * 1800];
        for _ in 0..4 {
            slint::platform::update_timers_and_animations();
            window.request_redraw();
            window.draw_if_needed(|r| { r.render(&mut retina, 2400); });
        }
        let green = [146,173,118];
        let brown = [183,155,112];
        let orange = [217,155,118];
        let bg = [27,29,35];
        let top = (0..1800).find(|y| {
            let p = retina[y * 2400 + 394]; [p.r,p.g,p.b] == green
        }).expect("Retina graph must render the download-only bar");
        for i in 0..NET_HISTORY_LEN {
            let end = (51.0 + ((i + 1) as f64 * 249.0 / NET_HISTORY_LEN as f64).round()) as usize * 2;
            for x in [end - 2, end - 1] {
                let color = [brown, brown, brown, green, bg, orange][i / 10];
                let p = retina[(top + 84) * 2400 + x];
                for (value, (color, bg)) in [p.r,p.g,p.b].into_iter().zip(color.into_iter().zip(bg)) {
                    let expected = color as f32 * 0.4 + bg as f32 * 0.6;
                    assert!((value as f32 - expected).abs() <= 2.0, "Retina separator {i} lost its fractional coverage");
                }
            }
        }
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
            let mut demo = (0..60)
                .map(|i| {
                    let noise = |n: f64| {
                        let n = (n * 37.31 + 2.7).sin() * 43758.5453;
                        n - n.floor()
                    };
                    NetworkSample {
                        tx: ((9.0 + noise(i as f64) * 20.0) * 1048576.0) as u64,
                        rx: ((15.0 + noise(i as f64 + 93.0) * 23.0) * 1048576.0) as u64,
                        at: Some(at - chrono::Duration::seconds(59 - i)),
                    }
                })
                .collect::<Vec<_>>();
            demo[59].tx = (38.1 * 1048576.0) as u64;
            demo[59].rx = (30.6 * 1048576.0) as u64;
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
            server.net = vec![("enp4s0f0".into(), demo[59].rx, demo[59].tx)];
            server.net_hist = demo;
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
