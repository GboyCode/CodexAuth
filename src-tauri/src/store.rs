use crate::{auth::*, crypto::Vault, data, engine::Profile, Fail, Result};
use serde_json::{json, Value as V};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;
pub const EXT: &str = if cfg!(windows) { "dpapi" } else { "keychain" };
pub fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn atomic(path: &Path, s: &str) -> Result<()> {
    let parent = path.parent().ok_or("路径无效")?;
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(s.as_bytes())?;
    f.as_file().sync_all()?;
    for n in 0..5 {
        match f.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) if cfg!(windows) && n < 4 => {
                f = e.file;
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    Err("写入失败。".into())
}
pub fn replace(path: &Path, s: Option<&str>) -> Result<()> {
    if let Some(s) = s {
        atomic(path, s)
    } else if path.try_exists()? {
        Ok(data::retry_file_op(|| fs::remove_file(path))?)
    } else {
        Ok(())
    }
}
pub fn config(s: &str) -> Result<String> {
    const KEY: &str = "cli_auth_credentials_store";
    let body = s.trim_start_matches('\u{feff}');
    let doc = toml_edit::Document::parse(body).map_err(|_| "Codex 配置格式异常，已保留原文件。")?;
    if let Some(item) = doc.get(KEY) {
        if item.as_str() == Some("file") {
            return Ok(s.into());
        }
        let range = item
            .as_value()
            .and_then(|v| v.span())
            .ok_or("配置项格式异常。")?;
        Ok(format!(
            "{}\"file\"{}",
            &s[..s.len() - body.len() + range.start],
            &body[range.end..]
        ))
    } else {
        let nl = if body.is_empty() {
            ""
        } else if body.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        Ok(format!(
            "{}{KEY} = \"file\"{nl}{body}",
            &s[..s.len() - body.len()]
        ))
    }
}
pub fn defaults() -> V {
    json!({"language":"zh-CN","quotaMode":"local","trayQuotaMode":"follow","lastProvider":"codex","launchAtLogin":false,"restartAfterSwitch":true,"autoRefreshQuota":true,"tokenKeepAlive":true,"autoSwitchOnLimit":false,"switchOnExhaustion":false,"resumeOnSwitch":false,"autoSwitchCountdownSeconds":5,"autoResetOnWeeklyLimit":false,"autoSwitchEnabledAt":null,"widgetBounds":null,"recoveryCountdownPosition":null})
}
pub struct Store {
    pub profile: Profile,
    pub root: PathBuf,
    pub home: PathBuf,
    pub index: V,
    last: Option<String>,
    pub blocked: bool,
}
impl Store {
    pub fn new(profile: Profile) -> Self {
        Self {
            home: profile.home.clone(),
            root: profile.root(),
            profile,
            index: json!({"version":1,"accounts":[],"activeAccountId":null,"settings":defaults(),"deletedIdentityKeys":[]}),
            last: None,
            blocked: false,
        }
    }
    pub fn setting(&self, k: &str) -> &V {
        &self.index["settings"][k]
    }
    pub fn rows(&self) -> &[V] {
        self.index["accounts"].as_array().expect("validated index")
    }
    pub fn rows_mut(&mut self) -> &mut Vec<V> {
        self.index["accounts"]
            .as_array_mut()
            .expect("validated index")
    }
    pub fn pos(&self, id: &str) -> Result<usize> {
        self.rows()
            .iter()
            .position(|a| a["id"] == id)
            .ok_or_else(|| "未找到账号。".into())
    }
    pub fn find(&self, k: &str) -> Option<usize> {
        self.rows().iter().position(|a| key(&a["identity"]) == k)
    }
    pub fn current(&self) -> Result<Auth> {
        Auth::parse(fs::read_to_string(self.home.join("auth.json"))?)
    }
    pub fn blob(&self, id: &str) -> PathBuf {
        self.root.join("accounts").join(format!("{id}.{EXT}"))
    }
    pub(crate) fn vault(&mut self, existing: bool) -> Result<&Vault> {
        if self.profile.vault.is_none() {
            if self.profile.isolated && cfg!(target_os = "macos") {
                return Err("开发环境禁止使用真实钥匙串。".into());
            }
            let mut required = existing
                || self.profile.verify
                || self.root.join("switch.pending").try_exists()?
                || self
                    .root
                    .join("before-tauri-v1/switch.pending")
                    .try_exists()?
                || self.root.join("antigravity/vault.json").try_exists()?;
            for dir in [
                "accounts",
                "backups",
                "before-tauri-v1/accounts",
                "before-tauri-v1/backups",
                "antigravity/backups",
            ] {
                let path = self.root.join(dir);
                if !required && path.try_exists()? {
                    for f in fs::read_dir(path)? {
                        let ext = if dir == "antigravity/backups" {
                            "json"
                        } else {
                            EXT
                        };
                        if f?.path().extension().is_some_and(|v| v == ext) {
                            required = true;
                            break;
                        }
                    }
                }
            }
            self.profile.vault = Some(Vault::open(required)?)
        }
        self.profile
            .vault
            .as_ref()
            .ok_or_else(|| "系统凭据不可用。".into())
    }
    pub fn seal(&mut self, s: &str) -> Result<String> {
        self.writable()?;
        self.vault(false)?.protect(s)
    }
    pub fn unseal(&mut self, s: &str) -> Result<String> {
        self.vault(true)?.unprotect(s)
    }
    pub fn saved(&mut self, id: &str) -> Result<Auth> {
        let i = self.pos(id)?;
        let raw = fs::read_to_string(self.blob(id))?;
        let a = Auth::parse(self.unseal(&raw)?)?;
        if a.key() != key(&self.rows()[i]["identity"]) {
            return Err("凭据与索引身份不一致。".into());
        }
        Ok(a)
    }
    pub fn writable(&self) -> Result<()> {
        if self.profile.verify || self.blocked {
            return Err("账号库只读，请检查恢复记录。".into());
        }
        if read(&self.root.join("accounts.json"))? != self.last {
            return Err("账号索引已被其他程序修改，请重新启动。".into());
        }
        Ok(())
    }
    pub fn commit(&mut self) -> Result<()> {
        self.writable()?;
        let next = serde_json::to_string_pretty(&self.index)? + "\n";
        atomic(&self.root.join("accounts.json"), &next)?;
        self.last = Some(next);
        Ok(())
    }
    pub fn edit(&mut self, f: impl FnOnce(&mut V) -> Result<()>) -> Result<()> {
        let prev = self.index.clone();
        let res = f(&mut self.index).and_then(|_| self.commit());
        if res.is_err() {
            self.index = prev
        }
        res
    }
    pub fn configure(&self) -> Result<()> {
        self.writable()?;
        data::mkdir(&self.home)?;
        let file = self.home.join("config.toml");
        let old = read(&file)?;
        let next = config(old.as_deref().unwrap_or(""))?;
        if old.as_ref() != Some(&next) {
            if let Some(s) = &old {
                data::write(
                    &self
                        .home
                        .join(format!("config.toml.coding-auth-backup-{}", uuid())),
                    s.as_bytes(),
                    true,
                )?
            }
            if read(&file)? != old {
                return Err("配置在保存前发生变化。".into());
            }
            atomic(&file, &next)?;
        }
        Ok(())
    }
    pub fn open(&mut self) -> Result<()> {
        self.last = read(&self.root.join("accounts.json"))?;
        if let Some(raw) = &self.last {
            let mut index: V = serde_json::from_str(raw)?;
            if index["version"] != 1 || !index["accounts"].is_array() {
                return Err("无法验证旧版账号索引，已保留原文件。".into());
            }
            let mut settings = defaults();
            if let Some(o) = index["settings"].as_object() {
                settings.as_object_mut().unwrap().extend(o.clone())
            }
            for (k, v) in defaults().as_object().unwrap() {
                if v.is_boolean() && !settings[k].is_boolean() {
                    settings[k] = v.clone()
                }
            }
            if settings["language"] != "en" {
                settings["language"] = json!("zh-CN")
            }
            settings["quotaMode"] = json!("local");
            if !matches!(
                settings["trayQuotaMode"].as_str(),
                Some("follow" | "codex" | "gravity")
            ) {
                settings["trayQuotaMode"] = json!("follow");
            }
            if settings["lastProvider"] != "gravity" {
                settings["lastProvider"] = json!("codex");
            }
            if !settings["autoSwitchCountdownSeconds"]
                .as_u64()
                .is_some_and(|x| x <= 300)
            {
                settings["autoSwitchCountdownSeconds"] = json!(5)
            }
            if settings["autoSwitchOnLimit"] == true
                && !settings["autoSwitchEnabledAt"]
                    .as_i64()
                    .is_some_and(|t| t > 0)
            {
                settings["autoSwitchEnabledAt"] = json!(ms())
            }
            index["settings"] = settings;
            if !index["deletedIdentityKeys"].is_array() {
                index["deletedIdentityKeys"] = json!([])
            }
            self.index = index;
            let mut ids = HashSet::new();
            for i in 0..self.rows().len() {
                let id = text(&self.rows()[i]["id"]).to_owned();
                if Uuid::parse_str(&id).is_err() || id.len() != 36 || !ids.insert(id.clone()) {
                    return Err("索引标识无效。".into());
                }
                let a = self.saved(&id)?;
                if !self.profile.verify && self.rows()[i]["authFingerprint"].is_null() {
                    a.mark(&mut self.rows_mut()[i], false)
                }
            }
        } else if self.profile.verify {
            return Err("未找到账号库。".into());
        }
        if self.profile.verify {
            return Ok(());
        }
        for dir in ["accounts", "backups", "login-sessions"] {
            data::mkdir(&self.root.join(dir))?
        }
        if self.last.is_some() {
            self.finish_purge()?;
            data::backup(&self.root)?
        } else {
            self.rebuild()?
        }
        for f in fs::read_dir(self.root.join("login-sessions"))? {
            let f = f?;
            if f.file_type()?.is_dir() && f.file_name().to_string_lossy().starts_with("login-") {
                fs::remove_dir_all(f.path())?
            }
        }
        Ok(())
    }
    fn rebuild(&mut self) -> Result<()> {
        let mut seen = HashSet::new();
        let mut skipped = 0;
        for item in fs::read_dir(self.root.join("accounts"))? {
            let entry = item?;
            let p = entry.path();
            if !entry.file_type()?.is_file() || !p.extension().is_some_and(|e| e == EXT) {
                continue;
            }
            let Some(id) = p
                .file_stem()
                .and_then(|x| x.to_str())
                .filter(|id| id.len() == 36 && Uuid::parse_str(id).is_ok())
            else {
                continue;
            };
            let a = Auth::parse(self.unseal(&fs::read_to_string(&p)?)?)?;
            if !seen.insert(a.key()) {
                skipped += 1;
                continue;
            }
            let mut row = a.record("");
            row["id"] = json!(id);
            self.rows_mut().push(row);
        }
        if !self.rows().is_empty() {
            data::backup(&self.root)?;
            self.index["recovery"] = json!({"at":now(),"recovered":self.rows().len(),"skipped":skipped,"path":self.root.join("before-tauri-v1")});
            self.installations(None);
            self.commit()?;
        }
        Ok(())
    }
    pub fn installations(&mut self, current: Option<usize>) {
        let disk = fs::read_to_string(self.home.join("installation_id"))
            .ok()
            .and_then(|s| Uuid::parse_str(s.trim()).ok());
        let mut used = HashSet::new();
        let reserved = self
            .rows()
            .iter()
            .filter_map(|r| Uuid::parse_str(text(&r["installationId"])).ok())
            .collect::<HashSet<_>>();
        for i in current
            .into_iter()
            .chain((0..self.rows().len()).filter(|i| Some(*i) != current))
        {
            let old = Uuid::parse_str(text(&self.rows()[i]["installationId"])).ok();
            let value = old
                .or_else(|| disk.filter(|d| current == Some(i) && !reserved.contains(d)))
                .filter(|v| used.insert(*v))
                .unwrap_or_else(Uuid::new_v4);
            used.insert(value);
            self.rows_mut()[i]["installationId"] = json!(value.to_string())
        }
    }
    pub fn backup(&mut self, reason: &str, raw: &str) -> Result<()> {
        let encoded = self.seal(raw)?;
        let prefix = if reason == "project" {
            "codex-project-state-".to_string()
        } else {
            format!("auth-{reason}-")
        };
        let dir = self.root.join("backups");
        let name = format!("{prefix}{}.json.{EXT}", uuid());
        data::write(&dir.join(name), encoded.as_bytes(), true)?;
        Ok(())
    }
    pub fn maintenance(&mut self) -> Result<()> {
        let mut files = [Vec::new(), Vec::new()];
        for entry in fs::read_dir(self.root.join("backups"))? {
            let f = entry?;
            let name = f.file_name().to_string_lossy().to_string();
            if !f.file_type()?.is_file() {
                continue;
            }
            if name.ends_with(".json") && name.starts_with("auth-") {
                let raw = fs::read_to_string(f.path())?;
                // A crash can leave both files. Only remove the plaintext
                // once we have a matching, decryptable copy.
                let dest = f.path().with_extension(format!("json.{EXT}"));
                if let Some(existing) = read(&dest)? {
                    if self.unseal(&existing)? != raw {
                        self.backup("migration", &raw)?;
                    }
                } else {
                    data::write(&dest, self.seal(&raw)?.as_bytes(), true)?;
                }
                if fs::read_to_string(f.path())? == raw {
                    fs::remove_file(f.path())?
                }
            } else if name.ends_with(&format!(".json.{EXT}")) {
                files[usize::from(name.starts_with("codex-project-state-"))]
                    .push((f.metadata()?.modified()?, f.path()));
            }
        }
        for (list, limit) in files.iter_mut().zip([60, 5]) {
            list.sort();
            for (_, p) in list.iter().rev().skip(limit) {
                let _ = fs::remove_file(p);
            }
        }
        Ok(())
    }
    pub fn sync(&mut self, manual: Option<&str>) -> Result<bool> {
        let a = self.current()?;
        let k = a.key();
        let existing = self.find(&k);
        if manual.is_none()
            && existing.is_none()
            && self.index["deletedIdentityKeys"]
                .as_array()
                .is_some_and(|v| v.iter().any(|d| *d == k))
        {
            return Ok(false);
        }
        if let Some(i) = existing {
            let row = &self.rows()[i];
            if manual.is_none()
                && row["authFingerprint"] == hash(&a.raw)
                && self.index["activeAccountId"] == row["id"]
                && row["installationId"].is_string()
            {
                return Ok(false);
            }
        }
        let trusted = manual.is_some()
            || existing.is_some_and(|i| {
                let v = &self.rows()[i]["refreshTokenFingerprint"];
                v.is_string() && *v != hash(text(&a.parsed["tokens"]["refresh_token"]))
            });
        self.save_batch(
            vec![(a, manual.unwrap_or("").to_string(), trusted, false)],
            true,
        )?;
        Ok(true)
    }
    // Commit all blobs and metadata together, rolling back on an I/O error.
    pub fn save_batch(
        &mut self,
        items: Vec<(Auth, String, bool, bool)>,
        active: bool,
    ) -> Result<()> {
        self.save_batch_with(items, active, |_| Ok(()))
    }

    // Stage metadata and verify the new blobs before committing the same index.
    pub fn save_batch_with(
        &mut self,
        items: Vec<(Auth, String, bool, bool)>,
        active: bool,
        finish: impl FnOnce(&mut Store) -> Result<()>,
    ) -> Result<()> {
        self.writable()?;
        let prev = self.index.clone();
        let mut undo = vec![];
        let result = (|| {
            let mut current = None;
            for (auth, label, trust, risk) in items {
                let k = auth.key();
                let i = if let Some(i) = self.find(&k) {
                    i
                } else {
                    self.rows_mut().push(auth.record(&label));
                    self.rows().len() - 1
                };
                let id = text(&self.rows()[i]["id"]).to_string();
                let path = self.blob(&id);
                let old = read(&path)?;
                // DPAPI produces different ciphertext for the same session.
                let unchanged = old
                    .as_ref()
                    .is_some_and(|s| self.unseal(s).is_ok_and(|raw| raw == auth.raw));
                if !unchanged {
                    let sealed = self.seal(&auth.raw)?;
                    if let Some(s) = &old {
                        data::write(
                            &self
                                .root
                                .join(format!("backups/auth-before-sync-{}.json.{EXT}", uuid())),
                            s.as_bytes(),
                            true,
                        )?;
                    }
                    undo.push((path.clone(), old));
                    atomic(&path, &sealed)?;
                }
                let switched = active
                    && (self.index["activeAccountId"] != id
                        || self.rows()[i]["lastSwitchedAt"].is_null());
                let row = &mut self.rows_mut()[i];
                auth.mark(row, trust);
                if !label.trim().is_empty() {
                    row["displayName"] = auth.label(&label)
                }
                if risk {
                    row["needsReauth"] = json!(true);
                    row["reauthMarkedAt"] = now();
                    row["reauthReason"] =
                        json!("导入的凭证较旧或无法确认新旧，请在 Codex 中重新登录后保存。")
                }
                if switched {
                    row["lastSwitchedAt"] = now()
                }
                if active {
                    self.index["activeAccountId"] = json!(id);
                    current = Some(i)
                }
                if let Some(v) = self.index["deletedIdentityKeys"].as_array_mut() {
                    v.retain(|s| *s != k)
                }
            }
            finish(self)?;
            self.installations(
                current.or_else(|| self.pos(text(&self.index["activeAccountId"])).ok()),
            );
            self.commit()
        })();
        if let Err(e) = result {
            self.index = prev;
            for (path, old) in undo.into_iter().rev() {
                if replace(&path, old.as_deref()).is_err() {
                    self.blocked = true;
                    return Err(Fail::from("凭据回滚失败，请检查加密备份。"));
                }
            }
            return Err(e);
        }
        Ok(())
    }
}
