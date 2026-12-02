use super::*;
use crate::config::key_library::{legacy_material, metadata, read_file};
use crate::ui::{KeyLibraryRow, SessionKeyIdentity};

// Stored imports can originate on either desktop OS. Older adopted keys also
// used their absolute source path as the automatic name.
fn source_name(value: &str) -> &str {
    value
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or("")
}

pub(super) fn refresh(w: &AppWindow, store: &ConfigStore) {
    let selected = usize::try_from(w.get_library_index())
        .ok()
        .and_then(|i| w.get_library_rows().row_data(i))
        .map(|k| k.fingerprint);
    let rows = store
        .cache
        .key_library
        .iter()
        .map(|k| {
            let refs: Vec<_> = store
                .sessions()
                .iter()
                .filter(|s| s.library_key == k.fingerprint)
                .map(|s| s.name.as_str())
                .collect();
            KeyLibraryRow {
                fingerprint: k.fingerprint.as_str().into(),
                name: if k.name == k.source {
                    source_name(&k.name)
                } else {
                    &k.name
                }
                .into(),
                algorithm: k.algorithm.as_str().into(),
                bits: k.bits as i32,
                source: source_name(&k.source).into(),
                refs: refs.len() as i32,
                sessions: refs.join("、").into(),
            }
        })
        .collect::<Vec<_>>();
    w.set_library_index(
        rows.iter()
            .position(|k| Some(&k.fingerprint) == selected.as_ref())
            .unwrap_or(0) as i32,
    );
    w.set_library_rows(ModelRc::new(VecModel::from(rows)));
}

pub(super) fn prepare(w: &AppWindow, store: &ConfigStore, session: Option<&Session>) {
    refresh(w, store);
    w.set_dialog_library_id("".into());
    w.set_dialog_library_mode(true);
    w.set_dialog_legacy_key(SessionKeyIdentity::default());
    let Some(s) = session.filter(|s| s.kind == SessionKind::Ssh && s.auth == AuthMethod::Key)
    else {
        return;
    };
    if s.private_key_path.is_empty() && s.private_key_inline.is_empty() {
        return;
    }
    if store.bound_key_matches(s) {
        w.set_dialog_library_id(s.library_key.as_str().into());
        return;
    }
    let display = if s.private_key_inline.is_empty() {
        let path = &s.private_key_path;
        SessionKeyIdentity {
            name: source_name(path).into(),
            source: t("外部私钥文件", "External key file").into(),
            ..Default::default()
        }
    } else {
        SessionKeyIdentity {
            name: t("会话内保存的私钥", "Private key saved in session").into(),
            ..Default::default()
        }
    };
    w.set_dialog_legacy_key(display);
    // An old key can live on an unavailable network volume. Show its source
    // immediately and obtain its public identity away from the editor thread.
    let weak = w.as_weak();
    let saved = s.clone();
    std::thread::spawn(move || {
        let identity = legacy_material(&saved)
            .map_err(|_| t("文件不可读", "File unreadable"))
            .and_then(|material| {
                metadata(&material, saved.password.as_str())
                    .map_err(|_| t("指纹不可用", "Fingerprint unavailable"))
            });
        let _ = weak.upgrade_in_event_loop(move |w| {
            if !w.get_dialog_open()
                || w.get_dialog_id().as_str() != saved.id
                || w.get_dialog_key_path().as_str() != saved.private_key_path
                || w.get_dialog_legacy_key().name.is_empty()
            {
                return;
            }
            let mut display = w.get_dialog_legacy_key();
            match identity {
                Ok((fp, alg, _)) => {
                    if let Some(key) = w
                        .get_library_rows()
                        .iter()
                        .find(|k| k.fingerprint.as_str() == fp)
                    {
                        display.name = key.name;
                    }
                    display.algorithm = alg.into();
                    display.fingerprint = fp.into();
                }
                Err(message) => display.status = message.into(),
            }
            w.set_dialog_legacy_key(display);
        });
    });
}

pub(super) fn apply(
    store: &ConfigStore,
    draft: &SessionDraft,
    existing: Option<&Session>,
    session: &mut Session,
) -> anyhow::Result<()> {
    if session.kind != SessionKind::Ssh || session.auth != AuthMethod::Key || !draft.library_mode {
        return Ok(());
    }
    if !draft.library_id.is_empty() {
        store.bind_library_key(session, draft.library_id.as_str())?;
        if !session.password.is_empty()
            && draft.password.is_empty()
            && !existing.is_some_and(|s| {
                s.library_key == draft.library_id.as_str()
                    || legacy_material(s)
                        .ok()
                        .and_then(|m| metadata(&m, s.password.as_str()).ok())
                        .is_some_and(|(fp, _, _)| fp == draft.library_id.as_str())
            })
        {
            session.password = Secret::default();
        }
    } else if let Some(old) =
        existing.filter(|s| !s.private_key_inline.is_empty() || !s.private_key_path.is_empty())
    {
        session.private_key_path = old.private_key_path.clone();
        session.private_key_inline = old.private_key_inline.clone();
    } else {
        anyhow::bail!(t(
            "请选择私钥，或切换到私钥文件 / 粘贴私钥",
            "Select a key or choose the file / paste option"
        ))
    }
    Ok(())
}

pub(super) fn register(
    w: &AppWindow,
    store: Rc<RefCell<ConfigStore>>,
    registry: Rc<WindowRegistry<slint::Weak<AppWindow>>>,
) {
    let weak = w.as_weak();
    w.on_library_entry(|id, rows| {
        rows.iter()
            .find(|k| k.fingerprint == id)
            .unwrap_or_default()
    });
    w.on_open_key_manager(move || {
        if let Some(w) = weak.upgrade() {
            if w.get_dialog_open() {
                if let Some(i) = w
                    .get_library_rows()
                    .iter()
                    .position(|k| k.fingerprint == w.get_dialog_library_id())
                {
                    w.set_library_index(i as i32);
                }
            }
            w.set_library_open(true);
        }
    });
    let weak = w.as_weak();
    w.on_library_browse(move || {
        DialogOwner::of_weak(&weak)
            .file()
            .set_title(t("选择原始私钥", "Choose private key"))
            .pick_file()
            .map(|p| p.to_string_lossy().to_string().into())
            .unwrap_or_default()
    });
    let weak = w.as_weak();
    w.on_library_change(move |action, id, value, pass| {
        let Some(w) = weak.upgrade() else {
            return SharedString::new();
        };
        let mut imported = None;
        let result = (|| -> anyhow::Result<()> {
            match action.as_str() {
                "import" | "adopt" => {
                    let (key, source) = if action == "adopt" {
                        let s = store
                            .borrow()
                            .get(w.get_dialog_id().as_str())
                            .cloned()
                            .ok_or_else(|| anyhow::anyhow!(t("会话不存在", "Session missing")))?;
                        (
                            legacy_material(&s)?,
                            if s.private_key_inline.is_empty() {
                                source_name(&s.private_key_path).to_owned()
                            } else {
                                s.name
                            },
                        )
                    } else {
                        let path = std::path::Path::new(id.as_str());
                        (
                            read_file(path)?,
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        )
                    };
                    let name = if value.trim().is_empty() {
                        source.as_str()
                    } else {
                        value.trim()
                    };
                    let fp = store.borrow_mut().import_library_key(
                        &key,
                        pass.as_str(),
                        name,
                        &source,
                    )?;
                    imported = Some(fp);
                }
                "rename" => store
                    .borrow_mut()
                    .update_library_key(id.as_str(), Some(value.as_str()))?,
                "delete" => {
                    store.borrow_mut().update_library_key(id.as_str(), None)?;
                }
                _ => anyhow::bail!("Unknown key action"),
            }
            Ok(())
        })();
        if let Err(e) = result {
            return e.to_string().into();
        }
        refresh(&w, &store.borrow());
        registry.broadcast_config_changed();
        if let Some(fp) = imported {
            if let Some(i) = w
                .get_library_rows()
                .iter()
                .position(|k| k.fingerprint.as_str() == fp)
            {
                w.set_library_index(i as i32);
            }
        }
        SharedString::new()
    });
}
