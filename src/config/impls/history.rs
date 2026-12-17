//! History-only transactions preserve concurrently saved connections and settings.
use super::config::{lock_config, read_config_snapshot};
use super::{ConfigStore, HistoryChange};
use anyhow::{Context, Result};
use std::fs;

const HISTORY_LIMIT: usize = 200;

pub(super) fn apply(history: &mut Vec<String>, changes: &[HistoryChange]) {
    for change in changes {
        match change {
            HistoryChange::Record(command) => {
                history.retain(|old| old != command);
                history.push(command.clone());
            }
            HistoryChange::Remove(command) => history.retain(|old| old != command),
            HistoryChange::Clear => history.clear(),
        }
    }
    if history.len() > HISTORY_LIMIT {
        history.drain(..history.len() - HISTORY_LIMIT);
    }
}

fn history_only_revision(base: Option<&str>, current: &str) -> bool {
    let without_history = |raw: &str| -> Option<serde_json::Value> {
        let mut value: serde_json::Value = serde_json::from_str(raw).ok()?;
        value.as_object_mut()?.remove("command_history");
        Some(value)
    };
    base.and_then(without_history)
        .zip(without_history(current))
        .is_some_and(|(a, b)| a == b)
}

impl ConfigStore {
    pub(crate) fn record_command_history(&mut self, command: String) -> Result<()> {
        if command.trim().is_empty() {
            return Ok(());
        }
        self.push_command_history(command.clone());
        self.pending_history
            .borrow_mut()
            .push(HistoryChange::Record(command));
        self.flush_command_history()
    }

    pub(crate) fn delete_command_history(&mut self, command: &str) -> Result<()> {
        self.cache.command_history.retain(|old| old != command);
        self.pending_history
            .borrow_mut()
            .push(HistoryChange::Remove(command.into()));
        self.flush_command_history()
    }

    pub(crate) fn clear_saved_command_history(&mut self) -> Result<()> {
        self.cache.command_history.clear();
        self.pending_history.borrow_mut().push(HistoryChange::Clear);
        self.flush_command_history()
    }

    pub(crate) fn refresh_command_history(&mut self) -> Result<()> {
        let _lock = lock_config(&self.path)?;
        let Some(raw) = read_config_snapshot(&self.path)? else {
            return Ok(());
        };
        let disk: serde_json::Value = serde_json::from_str(&raw)?;
        let _: super::ConfigFile = serde_json::from_value(disk.clone())
            .context("cannot update history: configuration is invalid")?;
        let mut history: Vec<String> = match disk.get("command_history") {
            Some(value) => serde_json::from_value(value.clone())?,
            None => Vec::new(),
        };
        apply(&mut history, &self.pending_history.borrow());
        self.cache.command_history = history;
        let base = self.disk_snapshot.borrow().clone();
        if history_only_revision(base.as_deref(), &raw) {
            *self.disk_snapshot.borrow_mut() = Some(raw);
        }
        Ok(())
    }

    pub(crate) fn flush_command_history(&mut self) -> Result<()> {
        if self.pending_history.borrow().is_empty() {
            return Ok(());
        }
        let lock = lock_config(&self.path)?;
        let Some(before) = read_config_snapshot(&self.path)? else {
            drop(lock);
            return self.save();
        };
        let mut disk: serde_json::Value = serde_json::from_str(&before)
            .context("cannot update history: configuration is invalid")?;
        anyhow::ensure!(
            disk.is_object(),
            "cannot update history: configuration is not an object"
        );
        let _: super::ConfigFile = serde_json::from_value(disk.clone())
            .context("cannot update history: configuration is invalid")?;
        let mut history: Vec<String> = match disk.get("command_history") {
            Some(value) => {
                serde_json::from_value(value.clone()).context("stored history is invalid")?
            }
            None => Vec::new(),
        };
        apply(&mut history, &self.pending_history.borrow());
        disk["command_history"] = serde_json::to_value(&history)?;
        let raw = serde_json::to_string_pretty(&disk)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, &raw).context("cannot write command history")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, &self.path).context("cannot publish command history")?;
        self.cache.command_history = history;
        self.pending_history.borrow_mut().clear();
        // Rebase the full-file revision only when concurrent changes were solely
        // history. A stale settings/session cache must still fail its full save.
        let base = self.disk_snapshot.borrow().clone();
        let same_rest = history_only_revision(base.as_deref(), &before);
        if base.as_deref() == Some(&before) || same_rest {
            *self.disk_snapshot.borrow_mut() = Some(raw.clone());
        }
        self.sync_backup(&raw);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestDir(std::path::PathBuf);
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn fixture() -> (TestDir, ConfigStore) {
        let dir =
            TestDir(std::env::temp_dir().join(format!("ms-history-{}", uuid::Uuid::new_v4())));
        fs::create_dir_all(&dir.0).unwrap();
        let store = crate::config::fixture_store(dir.0.join("sessions.json"), vec![]);
        store.save().unwrap();
        (dir, store)
    }
    fn other(store: &ConfigStore) -> ConfigStore {
        ConfigStore {
            path: store.path.clone(),
            backup_dir: None,
            cache: store.cache.clone(),
            key: store.key,
            disk_snapshot: std::cell::RefCell::new(store.disk_snapshot.borrow().clone()),
            pending_history: std::cell::RefCell::new(Vec::new()),
        }
    }
    fn disk(store: &ConfigStore) -> serde_json::Value {
        serde_json::from_slice(&fs::read(&store.path).unwrap()).unwrap()
    }

    #[test]
    fn parallel_history_writers_do_not_drop_either_process_records() {
        let (_dir, a) = fixture();
        let b = other(&a);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut jobs = Vec::new();
        for (prefix, mut store) in [("a", a), ("b", b)] {
            let barrier = barrier.clone();
            jobs.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..40 {
                    store
                        .record_command_history(format!("{prefix}-{i}"))
                        .unwrap();
                }
                store
            }));
        }
        let mut a = jobs.remove(0).join().unwrap();
        let _b = jobs.remove(0).join().unwrap();
        a.refresh_command_history().unwrap();
        assert_eq!(a.command_history().len(), 80);
        for prefix in ["a", "b"] {
            for i in 0..40 {
                assert!(a.command_history().contains(&format!("{prefix}-{i}")));
            }
        }
    }

    #[test]
    fn history_transactions_preserve_other_process_connections_settings_and_unknown_fields() {
        let (_dir, mut writer) = fixture();
        let mut stale = other(&writer);
        let mut session = crate::config::Session::new_empty();
        session.name = "new server".into();
        writer.cache.sessions.push(session);
        writer.save().unwrap();
        let mut before = disk(&writer);
        before["future_setting"] = serde_json::json!({"preserve":true});
        fs::write(&writer.path, serde_json::to_string(&before).unwrap()).unwrap();
        stale.record_command_history("docker ps".into()).unwrap();
        let after = disk(&writer);
        assert_eq!(after["sessions"], before["sessions"]);
        assert_eq!(after["future_setting"], before["future_setting"]);
        assert_eq!(after["command_history"], serde_json::json!(["docker ps"]));
        assert!(
            stale.save().is_err(),
            "history must not authorise stale full-file overwrites"
        );
    }

    #[test]
    fn two_writers_merge_records_without_resurrecting_deleted_or_cleared_commands() {
        let (_dir, mut a) = fixture();
        let mut b = other(&a);
        a.record_command_history("one".into()).unwrap();
        b.record_command_history("two".into()).unwrap();
        assert_eq!(b.command_history(), ["one", "two"]);
        a.delete_command_history("one").unwrap();
        b.record_command_history("three".into()).unwrap();
        assert_eq!(b.command_history(), ["two", "three"]);
        a.clear_saved_command_history().unwrap();
        b.record_command_history("fresh".into()).unwrap();
        assert_eq!(b.command_history(), ["fresh"]);
        a.refresh_command_history().unwrap();
        assert_eq!(a.command_history(), ["fresh"]);
        a.save().unwrap();
        b.record_command_history("fresh".into()).unwrap();
        b.save().unwrap(); // only concurrent history changed, so full-save revision is safe
    }

    #[test]
    fn failed_history_writes_keep_pending_operations_and_retry_without_losing_commands() {
        let (_dir, mut store) = fixture();
        let good = fs::read(&store.path).unwrap();
        let blocked = store.path.with_extension("json.tmp");
        fs::create_dir(&blocked).unwrap();
        assert!(store.record_command_history("first".into()).is_err());
        assert_eq!(store.command_history(), ["first"]);
        assert_eq!(fs::read(&store.path).unwrap(), good);
        fs::remove_dir(&blocked).unwrap();
        store.record_command_history("second".into()).unwrap();
        assert_eq!(
            disk(&store)["command_history"],
            serde_json::json!(["first", "second"])
        );
        assert!(store.pending_history.borrow().is_empty());
    }

    #[test]
    fn history_limit_only_evicts_old_unique_commands_and_refresh_preserves_pending_order() {
        let (_dir, mut store) = fixture();
        for i in 0..201 {
            store.push_command_history(format!("command {i}"));
        }
        store.save().unwrap();
        assert_eq!(store.command_history().len(), 200);
        assert_eq!(store.command_history()[0], "command 1");
        store.record_command_history("command 5".into()).unwrap();
        assert_eq!(store.command_history().len(), 200);
        assert_eq!(store.command_history().last().unwrap(), "command 5");
        let good = fs::read(&store.path).unwrap();
        fs::write(&store.path, b"invalid").unwrap();
        assert!(store.clear_saved_command_history().is_err());
        assert!(store.record_command_history("new".into()).is_err());
        fs::write(&store.path, good).unwrap();
        store.refresh_command_history().unwrap();
        assert_eq!(store.command_history(), ["new"]);
        store.flush_command_history().unwrap();
        assert_eq!(disk(&store)["command_history"], serde_json::json!(["new"]));
    }
}
