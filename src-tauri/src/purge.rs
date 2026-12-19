//! Intentional erasure never uses switch.pending or the logout backup path.
//! Only the live file needs a running-client check. A crash can resume cleanup
//! of this vault, never deletion of a later Codex login.
use crate::{
    auth::{hash, key, text, Auth},
    engine::Core,
    store::{atomic, read, replace, Store, EXT},
    Result,
};
use serde_json::{json, Value as V};
use std::{fs, path::Path};

const CHANGED: &str = "登录或账号库已变化，已停止清除。请刷新后重新核对账号。";
const INCOMPLETE: &str =
    "本机清除未完成。请检查账号库权限并重启本程序重试，请勿将本次操作视为已清除。";
pub fn confirmed(options: &V) -> bool {
    options["active"].is_boolean()
        && matches!(
            options["confirmation"].as_str(),
            Some("确认清除" | "DELETE")
        )
}

fn regular(path: &Path, directory: bool) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(CHANGED.into());
        }
    }
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(CHANGED.into());
    }
    Ok(true)
}

fn unchanged(path: &Path, original: &str) -> Result<()> {
    if !regular(path, false)? || read(path)?.as_deref() != Some(original) {
        return Err(CHANGED.into());
    }
    Ok(())
}

fn forget(index: &mut V, digest: &str) -> Result<()> {
    let id = index["activeAccountId"].clone();
    let rows = index["accounts"].as_array_mut().ok_or(CHANGED)?;
    rows.retain(|row| hash(&key(&row["identity"])) != digest);
    if !rows.iter().any(|row| row["id"] == id) {
        index["activeAccountId"] = V::Null;
        index["projectReceipt"] = V::Null;
    }
    if let Some(list) = index["deletedIdentityKeys"].as_array_mut() {
        list.retain(|v| hash(text(v)) != digest);
    }
    Ok(())
}

impl Store {
    // Only known vault filenames are candidates. No paths come from the UI.
    fn purge_copy(&mut self, path: &Path, digest: &str, journal: bool) -> Result<bool> {
        if !regular(path, false)? {
            return Ok(false);
        }
        let original = fs::read_to_string(path)?;
        let raw = if path.extension().is_some_and(|ext| ext == "json") {
            original.clone()
        } else {
            self.unseal(&original)?
        };
        if journal {
            let mut log: V = serde_json::from_str(&raw)?;
            let mut changed = false;
            for entry in log["entries"].as_array_mut().ok_or(CHANGED)? {
                if entry["name"] == "auth.json"
                    && entry["before"].is_string()
                    && hash(&Auth::parse(text(&entry["before"]).to_owned())?.key()) == digest
                {
                    entry["before"] = V::Null;
                    changed = true;
                }
            }
            if changed {
                let redacted = self.seal(&log.to_string())?;
                unchanged(path, &original)?;
                atomic(path, &redacted)?;
            }
            return Ok(changed);
        }
        if hash(&Auth::parse(raw)?.key()) != digest {
            return Ok(false);
        }
        unchanged(path, &original)?;
        replace(path, None)?;
        Ok(true)
    }

    pub(crate) fn finish_purge(&mut self) -> Result<V> {
        let pending = self.index["purgePending"].clone();
        if pending.is_null() {
            return Ok(V::Null);
        }
        let digest = text(&pending["identityHash"]);
        let id = text(&pending["id"]);
        if digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            || id.len() != 36
            || uuid::Uuid::parse_str(id).is_err()
            || self
                .rows()
                .iter()
                .any(|row| row["id"] == id || hash(&key(&row["identity"])) == digest)
        {
            return Err(CHANGED.into());
        }
        self.writable()?;
        let mut removed = 0;
        let mut unknown = 0;
        let root = self.root.clone();
        let old = root.join("before-tauri-v1");
        regular(&root, true)?;
        regular(&root.join("accounts"), true)?;
        let blob = self.blob(id);
        if regular(&blob, false)? {
            if !self.purge_copy(&blob, digest, false)? {
                return Err(CHANGED.into());
            }
            removed += 1;
        }
        for base in [&root, &old] {
            if !regular(base, true)? {
                continue;
            }
            if base == &old {
                let index = old.join("accounts.json");
                if regular(&index, false)? {
                    let raw = fs::read_to_string(&index)?;
                    match serde_json::from_str::<V>(&raw) {
                        Ok(mut data) if data["accounts"].is_array() => {
                            let before = data.clone();
                            forget(&mut data, digest)?;
                            if data != before {
                                unchanged(&index, &raw)?;
                                atomic(&index, &serde_json::to_string_pretty(&data)?)?;
                            }
                        }
                        _ => unknown += 1,
                    }
                }
            }
            for dir in ["accounts", "backups", ""] {
                let folder = base.join(dir);
                if !regular(&folder, true)? {
                    continue;
                }
                for file in fs::read_dir(folder)? {
                    let file = file?;
                    let name = file.file_name().to_string_lossy().into_owned();
                    let candidate = match dir {
                        "accounts" => name.ends_with(&format!(".{EXT}")),
                        "backups" => {
                            name.starts_with("auth-")
                                && (name.ends_with(".json")
                                    || name.ends_with(&format!(".json.{EXT}")))
                        }
                        _ => {
                            (base == &old && name == "switch.pending")
                                || name.starts_with("switch-conflict-")
                                    && name.ends_with(".encrypted")
                        }
                    };
                    if !candidate {
                        continue;
                    }
                    match self.purge_copy(&file.path(), digest, dir.is_empty()) {
                        Ok(true) => removed += 1,
                        Ok(false) => (),
                        // Never guess which account owns an unreadable legacy file.
                        Err(e) if e.code == "NATIVE" && e.message != CHANGED => unknown += 1,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        self.edit(|idx| {
            idx.as_object_mut().ok_or(CHANGED)?.remove("purgePending");
            Ok(())
        })?;
        Ok(json!({"removed":removed,"unknown":unknown}))
    }
}

impl Core {
    pub fn purge_account(&mut self, id: &str, options: &V) -> Result<V> {
        if !confirmed(options) || self.login.busy() {
            return Err("请完成登录流程并重新确认清除。".into());
        }
        self.store.writable()?;
        if self.store.root.join("switch.pending").try_exists()?
            || !self.store.index["purgePending"].is_null()
        {
            return Err(INCOMPLETE.into());
        }
        let active = options["active"] == true;
        regular(&self.store.root, true)?;
        regular(&self.store.root.join("accounts"), true)?;
        self.store.pos(id)?;
        regular(&self.store.blob(id), false)?;
        let k = self.store.saved(id)?.key();
        let digest = hash(&k);
        let path = self.store.home.join("auth.json");
        let inspect = || -> Result<Option<String>> {
            let live = if regular(&path, false)? {
                Some(Auth::parse(fs::read_to_string(&path)?)?)
            } else {
                None
            };
            if live.as_ref().is_some_and(|a| a.key() == k) != active {
                return Err(CHANGED.into());
            }
            Ok(live.map(|a| a.raw))
        };
        inspect()?;
        self.invalidate()?;
        if active && !self.store.profile.isolated && !self.stop_client(false)? {
            return Err(CHANGED.into());
        }
        self.store.writable()?;
        let live = inspect()?;
        if active {
            self.stopped()?;
            unchanged(&path, live.as_deref().ok_or(CHANGED)?)?;
            replace(&path, None)?;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(account, _, _)| account == id)
        {
            self.pending = None;
        }
        self.cache = None;
        // Commit the account removal and a credential-free retry marker together.
        self.store
            .edit(|idx| {
                forget(idx, &digest)?;
                idx["purgePending"] = json!({"id":id,"identityHash":digest});
                Ok(())
            })
            .map_err(|_| "清除中断，账号库未更新。请刷新并重新清除该账号。")?;
        let mut result = self.store.finish_purge().map_err(|_| {
            self.store.blocked = true;
            INCOMPLETE
        })?;
        if active && path.try_exists()? {
            return Err(
                "本机账号库已清除，但登录文件再次出现。请关闭其他客户端并检查 auth.json。".into(),
            );
        }
        result["active"] = json!(active);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data, engine::Profile, tests::auth};
    use std::sync::mpsc;
    fn fixture() -> (tempfile::TempDir, Core, String, String) {
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile {
            app_data: temp.path().join("app"),
            home: temp.path().join("home"),
            isolated: true,
            verify: false,
            #[cfg(windows)]
            vault: None,
            #[cfg(target_os = "macos")]
            vault: Some(crate::crypto::Vault::from_secret(b"local-test").unwrap()),
        };
        let mut core = Core::new(None, profile, mpsc::channel().0, Default::default());
        data::mkdir(&core.store.home).unwrap();
        core.store.open().unwrap();
        for name in ["other", "victim"] {
            fs::write(core.store.home.join("auth.json"), auth(name)).unwrap();
            core.store.sync(Some(name)).unwrap();
        }
        let victim = text(&core.store.rows()[1]["id"]).to_owned();
        let other = text(&core.store.rows()[0]["id"]).to_owned();
        data::backup(&core.store.root).unwrap();
        (temp, core, victim, other)
    }
    fn confirmation(active: bool) -> V {
        json!({"active":active,"confirmation":"确认清除"})
    }

    #[test]
    fn active_erasure_clears_only_matching_secrets_including_archives() {
        let (_tmp, mut core, id, other) = fixture();
        let root = core.store.root.clone();
        let old = root.join("before-tauri-v1");
        let home = core.store.home.clone();
        let blob = core.store.blob(&id);
        let other_blob = core.store.blob(&other);
        let other_cipher = fs::read(&other_blob).unwrap();
        let project = home.join(".codex-global-state.json");
        fs::write(&project, "keep").unwrap();
        core.store
            .backup(
                "before-sync",
                &auth("victim").replace("synthetic-only", "old"),
            )
            .unwrap();
        core.store.backup("before-switch", &auth("other")).unwrap();
        let plaintext = root.join("backups/auth-legacy.json");
        fs::write(&plaintext, auth("victim")).unwrap();
        let conflict = root.join("switch-conflict-test.encrypted");
        let journal = json!({"entries":[{"name":"auth.json","before":auth("victim")},{"name":"installation_id","before":"other-data"}]});
        fs::write(&conflict, core.store.seal(&journal.to_string()).unwrap()).unwrap();
        let report = core.purge_account(&id, &confirmation(true)).unwrap();
        assert_eq!(report, json!({"active":true,"removed":5,"unknown":0}));
        assert!(!home.join("auth.json").exists() && !blob.exists() && !plaintext.exists());
        assert!(!old
            .join("accounts")
            .join(blob.file_name().unwrap())
            .exists());
        assert_eq!(fs::read(&other_blob).unwrap(), other_cipher);
        assert_eq!(fs::read_to_string(&project).unwrap(), "keep");
        assert_eq!(core.store.saved(&other).unwrap().raw, auth("other"));
        for base in [&root, &old] {
            let raw = fs::read_to_string(base.join("accounts.json")).unwrap();
            assert!(!raw.contains("victim") && !raw.contains(&id) && !raw.contains("purgePending"));
        }
        let clean = core
            .store
            .unseal(&fs::read_to_string(&conflict).unwrap())
            .unwrap();
        assert!(clean.contains("other-data") && !clean.contains("synthetic-only"));
        assert_eq!(fs::read_dir(root.join("backups")).unwrap().count(), 1);
        assert!(!root.join("switch.pending").exists());
        assert!(core.store.index["activeAccountId"].is_null());
        core.store.open().unwrap();
        assert_eq!(core.store.rows().len(), 1);
    }

    #[test]
    fn bad_confirmation_or_changed_login_never_erases_a_file() {
        let (_tmp, mut core, id, other) = fixture();
        let live = core.store.home.join("auth.json");
        for options in [
            V::Null,
            json!(true),
            json!({"active":true,"confirmation":"确认"}),
            confirmation(false),
        ] {
            assert!(core.purge_account(&id, &options).is_err());
        }
        assert!(core.purge_account(&other, &confirmation(true)).is_err());
        assert_eq!(fs::read_to_string(&live).unwrap(), auth("victim"));
        fs::write(&live, auth("other")).unwrap();
        assert!(core.purge_account(&id, &confirmation(true)).is_err());
        assert_eq!(fs::read_to_string(live).unwrap(), auth("other"));
        assert!(core.store.saved(&id).is_ok() && core.store.saved(&other).is_ok());
    }

    #[test]
    fn standby_erasure_reports_unidentified_backups_and_leaves_live_login_intact() {
        let (_tmp, mut core, id, other) = fixture();
        let file = core
            .store
            .root
            .join(format!("backups/auth-unknown.json.{EXT}"));
        fs::write(&file, "unrecognized").unwrap();
        let report = core.purge_account(&other, &confirmation(false)).unwrap();
        assert_eq!(report["unknown"], 1);
        assert!(file.exists());
        assert_eq!(core.store.index["activeAccountId"], id);
        assert_eq!(core.store.current().unwrap().raw, auth("victim"));
        assert!(!core.store.blob(&other).exists());
    }

    #[test]
    fn unreadable_or_changed_live_identity_blocks_erasure() {
        let (_tmp, mut core, id, other) = fixture();
        let live = core.store.home.join("auth.json");
        fs::write(&live, "invalid").unwrap();
        for (account, active) in [(&id, true), (&other, false)] {
            assert!(core.purge_account(account, &confirmation(active)).is_err());
            assert!(core.store.saved(account).is_ok());
        }
        assert_eq!(fs::read_to_string(live).unwrap(), "invalid");
        assert!(core.store.index["purgePending"].is_null());
    }

    #[test]
    fn recovery_finishes_vault_only_without_deleting_a_new_login() {
        let (_tmp, mut core, id, other) = fixture();
        let digest = hash(&core.store.saved(&id).unwrap().key());
        core.store
            .edit(|idx| {
                forget(idx, &digest)?;
                idx["purgePending"] = json!({"id":id,"identityHash":digest});
                Ok(())
            })
            .unwrap();
        fs::write(core.store.home.join("auth.json"), auth("other")).unwrap();
        core.store.open().unwrap();
        assert_eq!(
            core.store.current().unwrap().raw,
            core.store.saved(&other).unwrap().raw
        );
        assert!(!core.store.blob(&id).exists());
        assert!(core.store.index["purgePending"].is_null());
    }
}
