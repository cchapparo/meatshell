use super::*;

/// When a firehose queue contains stale output ahead of its terminal `Closed`
/// event, keep the close notification and discard the obsolete output. The
/// disconnected tab is going to be reset anyway; replaying those bytes only
/// delays cleanup and can temporarily retain hundreds of megabytes.
pub(super) fn take_closed_event(events: &mut Vec<SessionEvent>) -> Option<SessionEvent> {
    let index = events
        .iter()
        .position(|event| matches!(event, SessionEvent::Closed(_)))?;
    let closed = events.swap_remove(index);
    events.clear();
    Some(closed)
}

pub(super) fn resolve_jump(store: &Rc<RefCell<ConfigStore>>, session: &Session) -> Result<Vec<Session>> {
    store.borrow().resolve_jump_chain(session)
}

pub(super) fn should_start_sftp(session: &Session) -> bool {
    // Shell-integration compatibility must not hide SFTP. Auto-login scripts
    // can require the shell hooks to be disabled while still using SFTP.
    session.kind == SessionKind::Ssh
}

/// Start a new transport in the existing tab. Enter uses the same path for
/// SSH and other terminal types; the tab menu only exposes it for SSH.
pub(super) fn reconnect_session_tab(ctx: &ConnectCtx, tab_id: &str, ssh_only: bool) -> bool {
    let Some(win) = ctx.weak.upgrade() else {
        return false;
    };
    let Some(tab) = win.get_tabs().iter().find(|tab| tab.id.as_str() == tab_id) else {
        return false;
    };
    if ssh_only && tab.ssh_state != SshTabState::Disconnected {
        return false;
    }
    let session_id = ctx
        .tab_statuses
        .lock()
        .unwrap()
        .get(tab_id)
        .filter(|status| status.state == 2)
        .map(|status| status.session_id.clone());
    let Some(session_id) = session_id else {
        return false;
    };
    let Some(session) = ctx.store.borrow().get(&session_id).cloned() else {
        return true;
    };
    if session.kind == SessionKind::Rdp || (ssh_only && session.kind != SessionKind::Ssh) {
        return true;
    }

    ctx.handles.borrow_mut().remove(tab_id);
    if let Some(sftp) = ctx.sftp_handles.lock().unwrap().remove(tab_id) {
        sftp.close();
    }
    // Archive the visible screen before giving the new shell its own parser.
    with_term_buf(&ctx.bufs, tab_id, |buffer| {
        if buffer.parser.screen().alternate_screen() {
            buffer.ingest(b"\x1b[?1049l");
        }
        let screen = buffer.parser.screen();
        let (rows, cols) = screen.size();
        let cursor_row = screen.cursor_position().0;
        buffer.history.extend((0..cursor_row).map(|row| {
            crate::terminal::HistLine::from(&crate::terminal::build_row(screen, row, cols))
        }));
        let excess = buffer
            .history
            .len()
            .saturating_sub(crate::terminal::MAX_HISTORY);
        buffer.history.drain(..excess);
        buffer.view_offset = 0;
        buffer.prev.clear();
        buffer.displayed_text.clear();
        buffer.csi_state = CsiState::Normal;
        buffer.csi_pending.clear();
        buffer.charset = crate::terminal::CharsetTracker::default();
        buffer.mouse_tracked = false;
        buffer.parser = vt100::Parser::new(rows, cols, 5000);
        if let Some(log) = buffer.session_log.as_mut() {
            log.note("reconnecting");
        }
    });
    if let Some(status) = ctx.tab_statuses.lock().unwrap().get_mut(tab_id) {
        status.state = 0;
    }
    ctx.sftp_last_cwd.lock().unwrap().remove(tab_id);
    let ssh = session.kind == SessionKind::Ssh;
    update_tab_row(&win, tab_id, |tab| {
        tab.ssh_state = if ssh {
            SshTabState::Connecting
        } else {
            SshTabState::None
        };
    });
    set_terminal_row(&win, tab_id, |terminal| {
        terminal.status = t("重连中...", "Reconnecting...").into();
        if ssh {
            terminal.sftp_status = t("SFTP 连接中...", "SFTP connecting...").into();
            terminal.sftp_loading = true;
        }
    });
    start_session_in_tab(tab_id, session, ctx);
    true
}

pub(super) fn disconnect_session_tab(ctx: &ConnectCtx, tab_id: &str) {
    let Some(win) = ctx.weak.upgrade() else {
        return;
    };
    if !win
        .get_tabs()
        .iter()
        .any(|tab| tab.id.as_str() == tab_id && tab.ssh_state == SshTabState::Connected)
    {
        return;
    }
    let handles = ctx.handles.borrow();
    let Some(handle) = handles.get(tab_id) else {
        return;
    };
    {
        let mut statuses = ctx.tab_statuses.lock().unwrap();
        let Some(status) = statuses.get_mut(tab_id) else {
            return;
        };
        if status.state != 1 {
            return;
        }
        status.state = TabStatus::DISCONNECTING;
    }
    update_tab_row(&win, tab_id, |tab| {
        tab.ssh_state = SshTabState::Disconnecting
    });
    set_terminal_row(&win, tab_id, |terminal| {
        terminal.status = t("正在断开...", "Disconnecting...").into();
    });
    if let Some(route) = ctx.tab_routes.lock().unwrap().get(tab_id) {
        route.lock().unwrap().stop_sftp(tab_id);
    }
    handle.close();
    if win.get_active_tab_id().as_str() == tab_id {
        refresh_sidebar(
            &win,
            &ctx.tab_statuses,
            &ctx.local_snap,
            &ctx.local_net_hist,
        );
    }
}

/// Spawn the shell (+ SFTP) workers and their event-pump threads for an
/// already-registered tab. Used by the initial connect and by in-place
/// reconnect (#79); the tab/terminal/parser must already exist.
pub(super) fn start_session_in_tab(tab_id: &str, session: Session, ctx: &ConnectCtx) {
    // A reconnect gets a fresh transport snapshot, including a change to direct TCP.
    if let Some(snapshot) = ctx.tab_statuses.lock().unwrap().get_mut(tab_id) {
        snapshot.connection_proxy.clear();
    }
    let has_sftp = should_start_sftp(&session);
    let (initial_cols, initial_rows) = *ctx.last_term_size.lock().unwrap();
    // Resolve every ancestor on the UI thread before starting any worker.
    // Invalid chains must never silently fall back to a direct connection.
    let jump = match resolve_jump(&ctx.store, &session) {
        Ok(jump) => jump,
        Err(error) => {
            if let (Some(win), Some(editor)) = (ctx.weak.upgrade(), ctx.editor.upgrade()) {
                apply_session_event_to_window(
                    &win, &editor, ctx.window_id, tab_id,
                    SessionEvent::Closed(error.to_string()),
                    &ctx.bufs, &ctx.render_gates, &ctx.tab_statuses,
                    &ctx.local_snap, &ctx.local_net_hist,
                );
            }
            return;
        }
    };
    clear_cancelled_credentials(&session.id);
    for hop in &jump {
        clear_cancelled_credentials(&hop.id);
    }
    let (handle, rx) = match session.kind {
        SessionKind::Ssh => spawn_session(
            ctx.runtime.handle(),
            tab_id.to_string(),
            session.clone(),
            jump.clone(),
            initial_cols,
            initial_rows,
        ),
        SessionKind::Serial => crate::terminal::serial::spawn_serial_session(
            ctx.runtime.handle(),
            tab_id.to_string(),
            session.clone(),
        ),
        SessionKind::Telnet => crate::terminal::telnet::spawn_telnet_session(
            ctx.runtime.handle(),
            tab_id.to_string(),
            session.clone(),
            initial_cols,
            initial_rows,
        ),
        SessionKind::Local => crate::terminal::local::spawn_local_session(
            ctx.runtime.handle(),
            tab_id.to_string(),
            session.clone(),
            initial_cols,
            initial_rows,
        ),
        SessionKind::Rdp => {
            // RDP sessions are handed to the system remote desktop client and
            // never get a tab (see `on_connect_session`), so this arm is only a
            // safety net for a saved session edited into another kind.
            tracing::warn!("RDP session cannot be hosted in a tab; not starting");
            return;
        }
    };
    let terminal_reply_tx = handle.commands.clone();
    let monitoring_enabled = ctx
        .weak
        .upgrade()
        .map(|window| !window.get_sidebar_collapsed() && !window.get_zen_mode())
        .unwrap_or(true);
    handle.set_resource_monitoring(monitoring_enabled);
    ctx.handles.borrow_mut().insert(tab_id.to_string(), handle);

    // Delivery route for this tab. Both pump threads hold the Arc and
    // re-read it on every batch, so a later detach/merge only rewrites the
    // route — the pumps keep running and target the new window (#tab-detach).
    let route = Arc::new(Mutex::new(TabRoute {
        window: ctx.weak.clone(),
        editor: ctx.editor.clone(),
        window_id: ctx.window_id,
        bufs: ctx.bufs.clone(),
        gates: ctx.render_gates.clone(),
        statuses: ctx.tab_statuses.clone(),
        local_snap: ctx.local_snap.clone(),
        net_hist: ctx.local_net_hist.clone(),
        sftp_handles: ctx.sftp_handles.clone(),
        sftp_stopped: false,
        sftp_last_cwd: ctx.sftp_last_cwd.clone(),
        follow_cd: ctx.sftp_follow_cd.clone(),
    }));
    if let Ok(mut routes) = ctx.tab_routes.lock() {
        routes.insert(tab_id.to_string(), route.clone());
    }

    // Separate SFTP connection for the same session (SSH only). It waits for
    // the interactive PTY to report Connected so a second SSH handshake cannot
    // contend with terminal startup on the same host/network path.
    let (sftp_evt_tx, sftp_ready_tx) = if has_sftp {
        let (sftp_tx, sftp_rx) = tokio::sync::mpsc::unbounded_channel::<SessionEvent>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
        let sftp_runtime = ctx.runtime.clone();
        let sftp_task_runtime = sftp_runtime.clone();
        // Read the handle map through the route at insertion time: if the tab
        // is dragged to another window while we connect, the route already
        // points at the destination and the handle must land there.
        let sftp_route = route.clone();
        let sftp_tab_id = tab_id.to_string();
        sftp_runtime.spawn(async move {
            // Password/host-key prompts can remain open while the user thinks.
            // Closing the shell drops ready_tx, cancelling this wait naturally.
            if ready_rx.await.is_err() {
                return;
            }
            tokio::task::yield_now().await;
            let route = sftp_route.lock().unwrap();
            if !route.sftp_stopped {
                let handle = spawn_sftp(sftp_task_runtime.handle(), session, jump, sftp_tx);
                route.sftp_handles.lock().unwrap().insert(sftp_tab_id, handle);
            }
        });
        (Some(sftp_rx), Some(ready_tx))
    } else {
        (None, None)
    };

    // --- Shell event pump (dedicated thread) ---
    {
        let route_pump = route.clone();
        let rt_pump = ctx.runtime.clone();
        let tab_id_pump = tab_id.to_string();
        std::thread::spawn(move || {
            let mut shell_rx = rx;
            let mut sftp_ready_tx = sftp_ready_tx;
            let mut cwd_debounce: Option<tokio::task::JoinHandle<()>> = None;
            // Reusable scratch so a fast firehose doesn't reallocate every batch.
            let mut drained: Vec<SessionEvent> = Vec::new();
            // This survives drain batches, so a stream of small events cannot
            // evade the frame checkpoint merely because of thread timing.
            let mut ingested_since_checkpoint = 0usize;
            loop {
                // Block for the first event, then sweep up everything else that's
                // already queued. A burst — e.g. `tail -f` on a busy log (#171) —
                // then collapses into ONE invoke_from_event_loop and (after merging
                // adjacent Output below) ONE vt100 ingest + render, instead of one
                // UI task per chunk flooding the event loop and freezing the app.
                match shell_rx.blocking_recv() {
                    None => break,
                    Some(first) => drained.push(first),
                }
                // Cap the sweep so an unending stream still yields to the renderer
                // between batches (keeps the UI live rather than starved).
                const DRAIN_CAP: usize = 2048;
                while drained.len() < DRAIN_CAP {
                    match shell_rx.try_recv() {
                        Ok(evt) => drained.push(evt),
                        Err(_) => break,
                    }
                }

                // Resolve the current delivery route once per batch: a tab that
                // was detached/merged mid-stream simply delivers this batch
                // to its new window (#tab-detach).
                let Ok(rt) = route_pump.lock().map(|g| g.clone()) else {
                    continue;
                };

                // A close marker can sit behind a large burst of Output events
                // in the unbounded channel. Handle it before ingesting anything
                // from this batch.
                if let Some(closed) = take_closed_event(&mut drained) {
                    if let Some(task) = cwd_debounce.take() {
                        task.abort();
                    }
                    let route_closed = route_pump.clone();
                    let tid = tab_id_pump.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        let rt_evt = {
                            let mut route = route_closed.lock().unwrap();
                            route.stop_sftp(&tid);
                            route.clone()
                        };
                        if let (Some(win), Some(editor)) =
                            (rt_evt.window.upgrade(), rt_evt.editor.upgrade())
                        {
                            apply_session_event_to_window(
                                &win,
                                &editor,
                                rt_evt.window_id,
                                &tid,
                                closed,
                                &rt_evt.bufs,
                                &rt_evt.gates,
                                &rt_evt.statuses,
                                &rt_evt.local_snap,
                                &rt_evt.net_hist,
                            );
                        }
                    });
                    break;
                }

                // Run CwdChanged side-effects here (off the UI thread), drop the
                // swallowed ones, and concatenate runs of Output into a single chunk
                // so the UI parses + renders the whole burst once.
                let mut ui_batch: Vec<SessionEvent> = Vec::with_capacity(drained.len());
                for evt in drained.drain(..) {
                    match evt {
                        SessionEvent::Connected => {
                            if let Some(ready) = sftp_ready_tx.take() {
                                let _ = ready.send(());
                            }
                            ui_batch.push(SessionEvent::Connected);
                        }
                        SessionEvent::CwdChanged(cwd) => {
                            // Shared map (not a thread-local) so manual SFTP
                            // navigation can clear the entry — then the very next
                            // OSC 7, same directory or not, snaps the panel back to
                            // the shell's cwd. Unchanged repeats (every prompt
                            // re-emits OSC 7) are ignored (#59).
                            let changed = match rt.sftp_last_cwd.lock() {
                                Ok(mut m) => {
                                    m.insert(tab_id_pump.clone(), cwd.clone()).as_deref()
                                        != Some(cwd.as_str())
                                }
                                Err(_) => false,
                            };
                            // Swallow when follow-cd is off: forwarding it would set
                            // sftp_loading without any ListDir to clear it (the #59
                            // stuck-"loading" trap).
                            if !changed || !rt.follow_cd.load(std::sync::atomic::Ordering::Relaxed)
                            {
                                continue;
                            }
                            if let Some(prev) = cwd_debounce.take() {
                                prev.abort();
                            }
                            let cwd_spawn = cwd.clone();
                            let sftp_h = rt.sftp_handles.clone();
                            let tid = tab_id_pump.clone();
                            cwd_debounce = Some(rt_pump.spawn(async move {
                                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                                if let Ok(handles) = sftp_h.lock() {
                                    if let Some(h) = handles.get(&tid) {
                                        h.list_dir(cwd_spawn);
                                    }
                                }
                            }));
                            ui_batch.push(SessionEvent::CwdChanged(cwd));
                        }
                        SessionEvent::Output(chunk) => {
                            // Merge with the immediately preceding Output so the
                            // whole run is one vt100 ingest + one render. Only
                            // *adjacent* chunks merge, so byte order (and any
                            // interleaved event) is preserved exactly. Cap the
                            // merged size so one batch can't monopolize the UI
                            // thread for hundreds of ms (#209).
                            if let Some(SessionEvent::Output(prev)) = ui_batch.last_mut() {
                                if prev.len() + chunk.len() <= OUTPUT_MERGE_BYTE_CAP {
                                    prev.push_str(&chunk);
                                } else {
                                    ui_batch.push(SessionEvent::Output(chunk));
                                }
                            } else {
                                ui_batch.push(SessionEvent::Output(chunk));
                            }
                        }
                        other => ui_batch.push(other),
                    }
                }
                if ui_batch.is_empty() {
                    continue;
                }

                // Ingest terminal output on this pump thread (not the UI thread).
                // Keep each Output event atomic: TermBuffer detects full-screen
                // redraw sequences within one ingest call, so artificial byte
                // splits could corrupt scrollback when they bisect such a refresh.
                let mut remaining_output_bytes: usize = ui_batch
                    .iter()
                    .map(|event| match event {
                        SessionEvent::Output(chunk) => chunk.len(),
                        _ => 0,
                    })
                    .sum();
                let has_immediate_ui_events = ui_batch.iter().any(event_requires_immediate_ui);
                let mut dirty_since_request = false;
                let mut ui_only: Vec<SessionEvent> = Vec::with_capacity(ui_batch.len());
                for evt in ui_batch {
                    match evt {
                        SessionEvent::Output(chunk) => {
                            let chunk_len = chunk.len();
                            let reply =
                                ingest_terminal_output(&rt.bufs, &tab_id_pump, chunk.as_bytes());
                            if !reply.is_empty() {
                                let _ = terminal_reply_tx.send(SessionCommand::TerminalReply(reply));
                            }
                            remaining_output_bytes =
                                remaining_output_bytes.saturating_sub(chunk_len);
                            dirty_since_request = true;

                            if record_ingested_chunk(chunk_len, &mut ingested_since_checkpoint) {
                                let ticket = request_tab_render(
                                    rt.window.clone(),
                                    &tab_id_pump,
                                    &rt.bufs,
                                    &rt.gates,
                                );
                                dirty_since_request = false;

                                // The event channel is intentionally unbounded
                                // today. Waiting while a large backlog exists would
                                // only move bytes from the terminal buffer into that
                                // channel and inflate memory, so catch up first and
                                // pace once the stream's tail is within reach.
                                if !has_immediate_ui_events
                                    && remaining_output_bytes <= PACED_LOCAL_BACKLOG_LIMIT
                                    && shell_rx.len() <= PACED_QUEUE_EVENT_LIMIT
                                {
                                    wait_for_ui_flush(ticket);
                                }
                            }
                        }
                        other => ui_only.push(other),
                    }
                }

                if dirty_since_request {
                    let _ =
                        request_tab_render(rt.window.clone(), &tab_id_pump, &rt.bufs, &rt.gates);
                }

                if ui_only.is_empty() {
                    continue;
                }

                let route = route_pump.clone();
                let tid = tab_id_pump.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let rt_evt = route.lock().unwrap().clone();
                    if let (Some(win), Some(editor)) =
                        (rt_evt.window.upgrade(), rt_evt.editor.upgrade())
                    {
                        for evt in ui_only {
                            apply_session_event_to_window(
                                &win,
                                &editor,
                                rt_evt.window_id,
                                &tid,
                                evt,
                                &rt_evt.bufs,
                                &rt_evt.gates,
                                &rt_evt.statuses,
                                &rt_evt.local_snap,
                                &rt_evt.net_hist,
                            );
                        }
                    }
                });
            }
        });
    }

    // --- SFTP event pump (separate thread, SSH only) ---
    if let Some(sftp_evt_tx) = sftp_evt_tx {
        let route_sftp = route.clone();
        let tab_id_sftp = tab_id.to_string();
        std::thread::spawn(move || {
            let mut sftp_rx = sftp_evt_tx;
            let mut drained: Vec<SessionEvent> = Vec::new();
            loop {
                match sftp_rx.blocking_recv() {
                    None => break,
                    Some(first) => drained.push(first),
                }
                const SFTP_DRAIN_CAP: usize = 256;
                while drained.len() < SFTP_DRAIN_CAP {
                    match sftp_rx.try_recv() {
                        Ok(evt) => drained.push(evt),
                        Err(_) => break,
                    }
                }
                // SFTP has its own transport and progress area. Its handshake
                // must not overwrite the shell's connection details.
                let ui_batch: Vec<SessionEvent> = drained.drain(..)
                    .filter_map(|event| match event {
                        SessionEvent::ConnectionProxy(_) => None,
                        SessionEvent::Status(status) => Some(SessionEvent::SftpStatus(status)),
                        other => Some(other),
                    })
                    .collect();
                if ui_batch.is_empty() {
                    continue;
                }
                let route = route_sftp.clone();
                let tid = tab_id_sftp.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let rt_s = {
                        let route = route.lock().unwrap();
                        if route.sftp_stopped {
                            return;
                        }
                        route.clone()
                    };
                    if let (Some(win), Some(editor)) =
                        (rt_s.window.upgrade(), rt_s.editor.upgrade())
                    {
                        for sftp_evt in ui_batch {
                            apply_session_event_to_window(
                                &win,
                                &editor,
                                rt_s.window_id,
                                &tid,
                                sftp_evt,
                                &rt_s.bufs,
                                &rt_s.gates,
                                &rt_s.statuses,
                                &rt_s.local_snap,
                                &rt_s.net_hist,
                            );
                        }
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::should_start_sftp;
    use crate::config::{Session, SessionKind};

    #[test]
    fn shell_compatibility_keeps_sftp_available() {
        let mut session = Session::new_empty();
        session.kind = SessionKind::Ssh;
        assert!(should_start_sftp(&session));

        session.disable_shell_integration = true;
        assert!(should_start_sftp(&session));
    }

    #[test]
    fn non_ssh_sessions_never_start_sftp() {
        let mut session = Session::new_empty();
        session.kind = SessionKind::Telnet;
        assert!(!should_start_sftp(&session));
    }
}
