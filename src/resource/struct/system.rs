use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::ssh::{ProcInfo, SystemDetails};

use sysinfo::{Disks, Networks, System};

/// Keep both directions in the same sample so their scale and timestamps agree.
#[derive(Debug, Clone, Default)]
pub(crate) struct NetworkSample {
    pub rx: u64,
    pub tx: u64,
    pub at: Option<chrono::DateTime<chrono::Local>>,
}

impl NetworkSample {
    pub fn new(rx: u64, tx: u64) -> Self {
        Self {
            rx,
            tx,
            at: Some(chrono::Local::now()),
        }
    }
}

/// Snapshot passed to the UI each tick.
#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub uptime: Option<u64>,
    pub load: Option<[f64; 3]>,
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub swap_percent: f32,
    pub mem_used_mib: u64,
    pub mem_total_mib: u64,
    pub swap_used_mib: u64,
    pub swap_total_mib: u64,
    pub net_rx_per_sec: u64,
    pub net_tx_per_sec: u64,
    /// Per-filesystem (mount, available_bytes, total_bytes).
    pub disks: Vec<(String, u64, u64)>,
}

/// Stateful sampler. Construct once per process and poll via [`Self::sample`].
pub struct SystemSampler {
    pub(super) sys: System,
    pub(super) nets: Networks,
    pub(super) disks: Disks,
    pub(super) last_rx_total: u64,
    pub(super) last_tx_total: u64,
    pub(super) last_instant: std::time::Instant,
}

#[derive(Clone, Default)]
pub(crate) struct TabStatus {
    pub(crate) host: String,
    pub(crate) user: String,
    pub(crate) session_id: String,
    /// Snapshot of the shell transport, independent of later settings changes.
    pub(crate) connection_proxy: String,
    pub(crate) state: u8,
    /// True for built-in local shell tabs (system:*). Those should show the
    /// local machine's resource panel, not the (empty) remote stats fields.
    pub(crate) is_local: bool,
    pub(crate) uptime: Option<u64>,
    pub(crate) load: Option<[f64; 3]>,
    pub(crate) cpu: f32,
    pub(crate) mem_used_kib: u64,
    pub(crate) mem_total_kib: u64,
    pub(crate) swap_used_kib: u64,
    pub(crate) swap_total_kib: u64,
    pub(crate) net: Vec<(String, u64, u64)>,
    pub(crate) selected_iface: String,
    pub(crate) net_hist_iface: String,
    pub(crate) net_hist: Vec<NetworkSample>,
    pub(crate) disks: Vec<(String, u64, u64)>,
    pub(crate) procs: Vec<ProcInfo>,
    pub(crate) sys: SystemDetails,
}

impl TabStatus {
    pub(crate) const DISCONNECTING: u8 = 3;
}

pub(crate) type TabStatuses = Arc<Mutex<HashMap<String, TabStatus>>>;
pub(crate) type LocalSnap = Arc<Mutex<SystemSnapshot>>;
pub(crate) type NetHist = Arc<Mutex<Vec<NetworkSample>>>;
