use super::{ConfigStore, Secret, Session};
use crate::i18n::t;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredKey {
    pub fingerprint: String,
    pub name: String,
    pub source: String,
    pub algorithm: String,
    pub bits: usize,
    // Always encrypted, including in the in-memory config and history snapshots.
    ciphertext: Secret,
}

pub(crate) fn read_file(path: &Path) -> Result<Secret> {
    const LIMIT: u64 = 1024 * 1024;
    if !std::fs::metadata(path)?.is_file() {
        bail!(t("请选择普通私钥文件", "Select a regular private key file"));
    }
    let file = std::fs::File::open(path).context(crate::i18n::t(
        "无法读取私钥文件",
        "cannot read private key file",
    ))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        bail!(crate::i18n::t(
            "私钥必须是小于 1 MiB 的普通文件",
            "private key must be a regular file smaller than 1 MiB"
        ));
    }
    let mut raw = zeroize::Zeroizing::new(String::new());
    file.take(LIMIT + 1).read_to_string(&mut raw).map_err(|_| {
        anyhow::anyhow!(crate::i18n::t(
            "私钥文件必须是 UTF-8 文本",
            "private key file must be UTF-8 text"
        ))
    })?;
    let private_key = Secret::new(std::mem::take(&mut *raw));
    if private_key.as_str().len() > LIMIT as usize {
        bail!("private key file exceeds the 1 MiB limit");
    }
    Ok(private_key)
}

pub(crate) fn metadata(material: &Secret, pass: &str) -> Result<(String, String, usize)> {
    use russh::keys::{HashAlg, PrivateKey};
    let text = material.as_str().trim();
    // OpenSSH and PuTTY include the public key even when their private part is locked.
    let public = if crate::ssh::ppk::is_ppk(text.as_bytes()) {
        crate::ssh::ppk::public_key(text.as_bytes())?
    } else if text.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----") {
        PrivateKey::from_openssh(text)?.public_key().clone()
    } else {
        russh::keys::decode_secret_key(text, (!pass.is_empty()).then_some(pass))?
            .public_key()
            .clone()
    };
    let data = public.key_data();
    let (label, bits) = if let Some(key) = data.rsa() {
        let n = key.n.as_positive_bytes().unwrap_or_default();
        (
            "RSA".to_string(),
            n.len() * 8 - n.first().map_or(0, |b| b.leading_zeros() as usize),
        )
    } else if let Some(key) = data.ecdsa() {
        let bits = match key.curve() {
            ssh_key::EcdsaCurve::NistP256 => 256,
            ssh_key::EcdsaCurve::NistP384 => 384,
            ssh_key::EcdsaCurve::NistP521 => 521,
        };
        ("ECDSA".to_string(), bits)
    } else if data.ed25519().is_some() {
        ("ED25519".to_string(), 256)
    } else {
        (public.algorithm().to_string(), 0)
    };
    Ok((public.fingerprint(HashAlg::Sha256).to_string(), label, bits))
}

pub(crate) fn legacy_material(session: &Session) -> Result<Secret> {
    if !session.private_key_inline.is_empty() {
        return Ok(session.private_key_inline.clone());
    }
    let path = session.private_key_path.trim().replace('\\', "/");
    read_file(Path::new(path.strip_suffix(".pub").unwrap_or(&path)))
}

impl ConfigStore {
    pub(crate) fn import_library_key(
        &mut self,
        material: &Secret,
        pass: &str,
        name: &str,
        source: &str,
    ) -> Result<String> {
        let (fingerprint, algorithm, bits) = metadata(material,pass).map_err(|_| anyhow!(t("无法识别私钥。请选择原始私钥；加密 PEM 请填写口令。", "Cannot read private key. Choose the private file and enter the passphrase for encrypted PEM.")))?;
        if self
            .cache
            .key_library
            .iter()
            .any(|k| k.fingerprint == fingerprint)
        {
            return Ok(fingerprint);
        }
        let ciphertext = Secret::new(Self::encrypt(&self.key, material.as_str())?);
        self.cache.key_library.push(StoredKey {
            fingerprint: fingerprint.clone(),
            algorithm,
            bits,
            name: name.into(),
            source: source.into(),
            ciphertext,
        });
        if let Err(e) = self.save() {
            self.cache.key_library.pop();
            return Err(e);
        }
        Ok(fingerprint)
    }

    pub(crate) fn bound_key_matches(&self, session: &Session) -> bool {
        !session.library_key.is_empty()
            && !session.private_key_inline.is_empty()
            && self
                .cache
                .key_library
                .iter()
                .find(|k| k.fingerprint == session.library_key)
                .and_then(|k| Self::try_decrypt(&self.key, k.ciphertext.as_str()))
                .map(Secret::new)
                .is_some_and(|s| s.as_str() == session.private_key_inline.as_str())
    }

    pub(crate) fn bind_library_key(&self, session: &mut Session, id: &str) -> Result<()> {
        let key = self
            .cache
            .key_library
            .iter()
            .find(|k| k.fingerprint == id)
            .ok_or_else(|| {
                anyhow!(t(
                    "私钥已移除，请重新选择",
                    "Key removed. Choose another key."
                ))
            })?;
        session.private_key_inline = Secret::new(
            Self::try_decrypt(&self.key, key.ciphertext.as_str())
                .ok_or_else(|| anyhow!(t("无法解密本地私钥", "Cannot decrypt local key")))?,
        );
        // Keep a session copy so portable session exports and existing SSH/SFTP/jump loaders work.
        session.private_key_path.clear();
        session.library_key = id.to_owned();
        Ok(())
    }

    pub(crate) fn update_library_key(&mut self, id: &str, name: Option<&str>) -> Result<()> {
        let index = self
            .cache
            .key_library
            .iter()
            .position(|k| k.fingerprint == id)
            .ok_or_else(|| anyhow!(t("私钥不存在", "Key not found")))?;
        if let Some(name) = name {
            let name = name.trim();
            if name.is_empty() {
                bail!(t("请输入名称", "Enter a name"));
            }
            let old = std::mem::replace(&mut self.cache.key_library[index].name, name.into());
            if let Err(e) = self.save() {
                self.cache.key_library[index].name = old;
                return Err(e);
            }
        } else {
            if self.sessions().iter().any(|s| s.library_key == id) {
                bail!(t("此私钥正在被会话引用", "This key is in use"));
            }
            let removed = self.cache.key_library.remove(index);
            if let Err(e) = self.save() {
                self.cache.key_library.insert(index, removed);
                return Err(e);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = include_str!("../../tests/fixtures/ppk-v3-ed25519.ppk");
    #[test]
    fn library_key_lifecycle_uses_real_ssh_material_and_persists_only_ciphertext() {
        let path = std::env::temp_dir().join(format!("key-library-{}.json", uuid::Uuid::new_v4()));
        let mut store = crate::config::fixture_store(path.clone(), vec![]);
        let key = Secret::new(KEY);
        let fp = store
            .import_library_key(&key, "", "node", "test.ppk")
            .unwrap();
        assert_eq!(
            store
                .import_library_key(&key, "", "duplicate", "copy.ppk")
                .unwrap(),
            fp
        );
        assert_eq!(store.cache.key_library.len(), 1);
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains("Private-Lines"));
        assert!(disk.contains("enc:v1:"));
        store.cache = serde_json::from_str(&disk).unwrap();
        let mut session = Session::new_empty();
        store.bind_library_key(&mut session, &fp).unwrap();
        assert!(store.bound_key_matches(&session));
        let auth = crate::ssh::load_session_private_key(&session, "").unwrap();
        assert_eq!(
            auth.public_key()
                .fingerprint(ssh_key::HashAlg::Sha256)
                .to_string(),
            fp
        );
        store.upsert(session.clone());
        store.update_library_key(&fp, Some("new name")).unwrap();
        assert!(store.update_library_key(&fp, None).is_err());
        assert_eq!(store.cache.key_library[0].name, "new name");
        store.remove(&session.id);
        store.update_library_key(&fp, None).unwrap();
        assert!(store.cache.key_library.is_empty());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn recognizes_locked_keys_from_their_public_component() {
        let key = Secret::new(include_str!(
            "../../tests/fixtures/ppk-v2-rsa-encrypted.ppk"
        ));
        let (fp, alg, bits) = metadata(&key, "").unwrap();
        let actual = crate::ssh::ppk::decode_ppk(key.as_str().as_bytes(), "v2-passphrase").unwrap();
        assert_eq!(
            fp,
            actual
                .public_key()
                .fingerprint(ssh_key::HashAlg::Sha256)
                .to_string()
        );
        assert_eq!(alg, "RSA");
        assert!(bits >= 1024);
        assert!(metadata(&Secret::new("not a private key"), "").is_err());
    }
}
