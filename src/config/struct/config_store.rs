use std::path::PathBuf;

use super::ConfigFile;

#[derive(Clone, Debug)]
pub(crate) enum HistoryChange {
    Record(String),
    Remove(String),
    Clear,
}

pub struct ConfigStore {
    /// Operations not yet durably written; retry them with the next history write.
    pub(crate) pending_history: std::cell::RefCell<Vec<HistoryChange>>,
    pub(crate) path: PathBuf,
    pub(crate) backup_dir: Option<PathBuf>,
    pub(crate) cache: ConfigFile,
    /// Ciphertext snapshot used to reject stale full-file writes.
    pub(crate) disk_snapshot: std::cell::RefCell<Option<String>>,
    /// ChaCha20-Poly1305 key loaded from (or freshly generated into)
    /// `secret.key` in the same directory as `sessions.json`.
    pub(crate) key: [u8; 32],
}
