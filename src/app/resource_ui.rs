use super::*;

pub(super) fn push_ring(buf: &mut Vec<NetworkSample>, val: NetworkSample) {
    if buf.len() != NET_HISTORY_LEN {
        *buf = vec![NetworkSample::default(); NET_HISTORY_LEN];
    }
    buf.remove(0);
    buf.push(val);
}

pub(super) fn record_network_history(st: &mut TabStatus) {
    let (name, rx, tx) = selected_iface(st);
    if st.net_hist_iface != name {
        st.net_hist.clear();
        st.net_hist_iface = name;
    }
    push_ring(&mut st.net_hist, NetworkSample::new(rx, tx));
}

/// Normalize both segments against the same total peak, preserving their ratio.
pub(super) fn network_model(buf: &[NetworkSample]) -> crate::ui::NetworkHistory {
    let peak = buf
        .iter()
        .map(|s| s.rx as f64 + s.tx as f64)
        .fold(1.0_f64, f64::max);
    let mut unit = 0;
    let mut divisor = 1.0;
    while peak / divisor >= 1024.0 && unit < 3 {
        divisor *= 1024.0;
        unit += 1;
    }
    // Human-readable shared ceiling, e.g. a 68.7 MB/s peak uses 75 MB/s.
    let magnitude = 10.0_f64.powf((peak / divisor).log10().floor());
    let ceiling = [1.0, 2.0, 2.5, 5.0, 7.5, 10.0]
        .into_iter()
        .map(|step| step * magnitude)
        .find(|value| *value >= peak / divisor)
        .unwrap_or(10.0 * magnitude);
    let scale = ceiling * divisor;
    let points = buf
        .iter()
        .map(|s| crate::ui::NetworkPoint {
            upload: (s.tx as f64 / scale) as f32,
            download: (s.rx as f64 / scale) as f32,
            up_text: format_bytes_per_sec(s.tx).into(),
            down_text: format_bytes_per_sec(s.rx).into(),
            total_text: format_bytes_per_sec(s.tx.saturating_add(s.rx)).into(),
            sampled_at: s
                .at
                .map(|at| at.format("%H:%M:%S").to_string())
                .unwrap_or_default()
                .into(),
            valid: s.at.is_some(),
        })
        .collect::<Vec<_>>();
    let number = |value: f64| {
        format!("{value:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    let first = buf.iter().find_map(|s| s.at);
    let last = buf.iter().rev().find_map(|s| s.at);
    let count = buf.iter().filter(|s| s.at.is_some()).count();
    let seconds = first.zip(last).map(|(first, last)| {
        let elapsed = (last - first).num_milliseconds().max(0) as f64 / 1000.0;
        // Include the oldest bar's sampling bucket at the left edge.
        let bucket = if count > 1 {
            elapsed / (count - 1) as f64
        } else {
            0.0
        };
        (elapsed + bucket).round() as i64
    });
    crate::ui::NetworkHistory {
        points: ModelRc::from(Rc::new(VecModel::from(points))),
        maximum: number(ceiling).into(),
        middle: number(ceiling / 2.0).into(),
        unit: ["B/s", "KB/s", "MB/s", "GB/s"][unit].into(),
        // Use actual sample times: SSH and background polling are slower than
        // local foreground polling, so 60 samples need not mean 60 seconds.
        span: seconds
            .filter(|s| *s > 0)
            .map(|s| format!("{s} {}", t("秒前", "s ago")))
            .unwrap_or_default()
            .into(),
    }
}

/// Build the filesystem-usage model (path, "avail/total", used fraction).
pub(super) fn disk_rows(disks: &[(String, u64, u64)]) -> Vec<DiskInfo> {
    disks
        .iter()
        .map(|(mount, avail, total)| {
            let used = total.saturating_sub(*avail);
            let percent = if *total > 0 {
                used as f32 / *total as f32
            } else {
                0.0
            };
            DiskInfo {
                path: mount.clone().into(),
                detail: format!("{}/{}", format_size(*avail), format_size(*total)).into(),
                percent,
            }
        })
        .collect()
}

pub(super) fn disk_model(disks: &[(String, u64, u64)]) -> ModelRc<DiskInfo> {
    ModelRc::from(Rc::new(VecModel::from(disk_rows(disks))))
}

/// Build the process-monitor model for the popup (#23). `cpu`/`mem` are
/// pre-formatted to one decimal; `cpu_frac` (0..1) drives the row's load bar.
pub(super) fn set_process_action_error(weak: &slint::Weak<ProcWindow>, message: &str) {
    if let Some(window) = weak.upgrade() {
        window.set_action_busy(false);
        window.set_action_error(true);
        window.set_action_status(message.into());
    }
}

/// A root login can signal any process directly. Non-root logins may signal
/// only their own processes; root and other users' processes require `su`.
pub(super) fn process_needs_root(current_user: &str, process_user: &str) -> bool {
    current_user != "root" && process_user != current_user
}

pub(super) fn proc_rows(procs: &[ProcInfo], current_user: &str, tab_id: &str) -> Vec<ProcRow> {
    procs
        .iter()
        .map(|p| ProcRow {
            tab_id: tab_id.into(),
            pid: p.pid.to_string().into(),
            user: p.user.clone().into(),
            cpu: format!("{:.1}", p.cpu).into(),
            mem: format!("{:.1}", p.mem).into(),
            command: p.command.clone().into(),
            cpu_frac: (p.cpu / 100.0).clamp(0.0, 1.0),
            mem_frac: (p.mem / 100.0).clamp(0.0, 1.0),
            own_process: !process_needs_root(current_user, &p.user),
        })
        .collect()
}

/// Rank raw percentages before clamping bars: a multi-core process may use
/// more than 100% CPU and must still sort ahead of a 100% process.
pub(super) fn top_process_rows(
    procs: &[ProcInfo],
    current_user: &str,
    tab_id: &str,
    sort: &str,
) -> Vec<ProcRow> {
    let value = |p: &ProcInfo| {
        let n = if sort == "mem" { p.mem } else { p.cpu };
        if n.is_finite() {
            n.max(0.0)
        } else {
            0.0
        }
    };
    let mut ranked = procs.to_vec();
    ranked.sort_by(|a, b| value(b).total_cmp(&value(a)).then(a.pid.cmp(&b.pid)));
    ranked.truncate(4);
    let max_cpu = ranked
        .iter()
        .map(|p| p.cpu)
        .filter(|n| n.is_finite())
        .fold(0.0_f32, f32::max);
    let max_mem = ranked
        .iter()
        .map(|p| p.mem)
        .filter(|n| n.is_finite())
        .fold(0.0_f32, f32::max);
    let mut rows = proc_rows(&ranked, current_user, tab_id);
    for (row, process) in rows.iter_mut().zip(&ranked) {
        let fraction = |n: f32, max: f32| {
            if max > 0.0 && n.is_finite() {
                (n / max).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        row.cpu_frac = fraction(process.cpu, max_cpu);
        row.mem_frac = fraction(process.mem, max_mem);
        let first = process.command.split_whitespace().next().unwrap_or("");
        row.command = first.rsplit('/').next().unwrap_or(first).into();
    }
    rows
}

#[cfg(test)]
#[path = "../../tests/app/process_monitor/mod.rs"]
mod process_row_tests;

pub(super) fn metric_rows(
    cpu: f32,
    mem: f32,
    swap: f32,
    mem_detail: impl Into<SharedString>,
    swap_detail: impl Into<SharedString>,
) -> Vec<SysMetricRow> {
    vec![
        SysMetricRow {
            label: "CPU".into(),
            percent: cpu,
            detail: "".into(),
            kind: 0,
        },
        SysMetricRow {
            label: t("内存", "Memory").into(),
            percent: mem,
            detail: mem_detail.into(),
            kind: 1,
        },
        SysMetricRow {
            label: t("交换", "Swap").into(),
            percent: swap,
            detail: swap_detail.into(),
            kind: 2,
        },
    ]
}

pub(super) fn net_rows(net: &[(String, u64, u64)]) -> Vec<SysNetRow> {
    net.iter()
        .map(|(name, rx, tx)| SysNetRow {
            name: name.clone().into(),
            up: format_bytes_per_sec(*tx).into(),
            down: format_bytes_per_sec(*rx).into(),
        })
        .collect()
}

pub(super) fn pairs_to_overview_rows(pairs: &[(String, String)]) -> Vec<SysInfoRow> {
    pairs
        .chunks(2)
        .map(|chunk| {
            let first = &chunk[0];
            let second = chunk.get(1);
            SysInfoRow {
                c1: first.0.clone().into(),
                c2: first.1.clone().into(),
                c3: second.map(|p| p.0.clone()).unwrap_or_default().into(),
                c4: second.map(|p| p.1.clone()).unwrap_or_default().into(),
                c5: "".into(),
            }
        })
        .collect()
}

pub(super) fn pairs_to_one_row(pairs: &[(String, String)]) -> Vec<SysInfoRow> {
    let value = |idx: usize| {
        pairs
            .get(idx)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| "-".to_string())
    };
    vec![SysInfoRow {
        c1: value(0).into(),
        c2: value(1).into(),
        c3: value(2).into(),
        c4: value(3).into(),
        c5: value(4).into(),
    }]
}

pub(super) fn pairs_to_rows(pairs: &[(String, String)], width: usize) -> Vec<SysInfoRow> {
    pairs
        .chunks(width)
        .filter(|chunk| {
            chunk
                .iter()
                .any(|(_, v)| !v.trim().is_empty() && v.trim() != "-")
        })
        .map(|chunk| {
            let value = |idx: usize| {
                chunk
                    .get(idx)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| "-".to_string())
            };
            SysInfoRow {
                c1: value(0).into(),
                c2: value(1).into(),
                c3: value(2).into(),
                c4: value(3).into(),
                c5: value(4).into(),
            }
        })
        .collect()
}

pub(super) fn cpu_usage_detail_rows(pairs: &[(String, String)]) -> Vec<SysInfoRow> {
    let value = |idx: usize| {
        pairs
            .get(idx)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| "0.0%".to_string())
    };
    let extra = pairs
        .iter()
        .skip(4)
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join(" / ");
    vec![SysInfoRow {
        c1: value(0).into(),
        c2: value(2).into(),
        c3: value(1).into(),
        c4: value(3).into(),
        c5: extra.into(),
    }]
}

pub(super) fn tuple5_rows(rows: &[(String, String, String, String, String)]) -> Vec<SysInfoRow> {
    rows.iter()
        .map(|r| SysInfoRow {
            c1: r.0.clone().into(),
            c2: r.1.clone().into(),
            c3: r.2.clone().into(),
            c4: r.3.clone().into(),
            c5: r.4.clone().into(),
        })
        .collect()
}

/// Mirror the main window's theme/scale/UI-font onto the detached process
/// window. Theme is a per-window Slint global, so a detached window keeps its
/// compile-time (dark) defaults until we copy these across (#23).
pub(super) fn sync_proc_theme(main: &AppWindow, proc: &ProcWindow) {
    proc.set_dark_mode(main.get_dark_mode());
    proc.set_ui_scale(main.get_ui_scale());
    proc.set_ui_font_family(main.get_ui_font_family());
    // Mirror the immersive wallpaper so the detached window shares the frosted
    // backdrop instead of a flat panel.
    proc.set_wallpaper_img(main.get_wallpaper_img());
    proc.set_wallpaper_active(main.get_wallpaper_active());
    proc.set_wp_accent(main.get_wp_accent());
    proc.set_wp_tint(main.get_wp_tint());
    proc.set_theme_palette_dark(main.get_theme_palette_dark());
    proc.set_theme_palette_light(main.get_theme_palette_light());
    proc.set_immersive_colors(main.get_immersive_colors());
}

pub(super) fn sync_system_info_theme(main: &AppWindow, sys: &SystemInfoWindow) {
    sys.set_dark_mode(main.get_dark_mode());
    sys.set_ui_scale(main.get_ui_scale());
    sys.set_ui_font_family(main.get_ui_font_family());
    sys.set_wallpaper_img(main.get_wallpaper_img());
    sys.set_wallpaper_active(main.get_wallpaper_active());
    sys.set_wp_accent(main.get_wp_accent());
    sys.set_wp_tint(main.get_wp_tint());
    sys.set_theme_palette_dark(main.get_theme_palette_dark());
    sys.set_theme_palette_light(main.get_theme_palette_light());
    sys.set_immersive_colors(main.get_immersive_colors());
}

pub(super) fn sync_editor_theme(main: &AppWindow, editor: &EditorWindow) {
    editor.set_dark_mode(main.get_dark_mode());
    editor.set_ui_scale(main.get_ui_scale());
    editor.set_ui_font_family(main.get_ui_font_family());
    editor.set_wallpaper_img(main.get_wallpaper_img());
    editor.set_wallpaper_active(main.get_wallpaper_active());
    editor.set_wp_accent(main.get_wp_accent());
    editor.set_wp_tint(main.get_wp_tint());
    editor.set_theme_palette_dark(main.get_theme_palette_dark());
    editor.set_theme_palette_light(main.get_theme_palette_light());
    editor.set_immersive_colors(main.get_immersive_colors());
}

pub(super) fn place_system_info_window(main: &AppWindow, sys: &SystemInfoWindow) {
    let Some((mon_x, mon_y, mon_w, mon_h)) = main
        .window()
        .with_winit_window(|ww| {
            let scale = ww.scale_factor().max(0.01);
            let monitor = ww.current_monitor().or_else(|| ww.primary_monitor())?;
            let pos = monitor.position();
            let size = monitor.size();
            Some((
                pos.x as f64 / scale,
                pos.y as f64 / scale,
                size.width as f64 / scale,
                size.height as f64 / scale,
            ))
        })
        .flatten()
    else {
        return;
    };

    let target_w = (mon_w * 0.5).clamp(760.0, (mon_w - 24.0).max(760.0));
    let target_h = (mon_h * 0.5).clamp(520.0, (mon_h - 24.0).max(520.0));
    let x = mon_x + (mon_w - target_w).max(0.0) / 2.0;
    let y = mon_y + (mon_h - target_h).max(0.0) / 2.0;

    // Use the Slint window API instead of the winit handle: hidden windows are
    // no longer materialized eagerly (they map on Wayland and pollute the
    // taskbar — see the vendor patch in i-slint-backend-winit), so the first
    // open may run before the native window exists. In that state the Slint
    // API stores the size/position on the adapter and applies it at creation;
    // with a live window it behaves like the winit calls did.
    sys.window()
        .set_size(slint::LogicalSize::new(target_w as f32, target_h as f32));
    sys.window()
        .set_position(slint::LogicalPosition::new(x as f32, y as f32));
}

/// Center the process monitor on the same physical monitor as the main window.
/// Physical coordinates avoid logical/physical rounding errors when the two
/// displays use different DPI scale factors. Keep the user's current process
/// window size; opening it should reposition, not reset a manual resize.
pub(super) fn place_process_window(main: &AppWindow, process: &ProcWindow) {
    let monitor = main
        .window()
        .with_winit_window(|ww| ww.current_monitor().or_else(|| ww.primary_monitor()))
        .flatten();
    let Some(monitor) = monitor else { return };
    let origin = monitor.position();
    let monitor_size = monitor.size();

    // The winit window may not exist yet on the first open (deferred creation,
    // see place_system_info_window); fall back to a zero size, which anchors
    // the window's top-left at the monitor center until the next open.
    // Wayland ignores client-side positioning entirely, so this only affects
    // X11/Windows first-open placement.
    let window_size = process
        .window()
        .with_winit_window(|ww| ww.outer_size())
        .unwrap_or_default();
    let x = origin.x + monitor_size.width.saturating_sub(window_size.width) as i32 / 2;
    let y = origin.y + monitor_size.height.saturating_sub(window_size.height) as i32 / 2;
    process
        .window()
        .set_position(slint::PhysicalPosition::new(x, y));
}
