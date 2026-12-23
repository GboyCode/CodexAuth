use crate::{
    auth::*,
    engine::Core,
    projects,
    store::{atomic, read, replace},
    Result,
};
use serde_json::{json, Value as V};
use std::fs;
const PROJECT: &str = ".codex-global-state.json";
const BAD: &str = "账号切换未完整恢复。请关闭 Codex 并检查存储权限和文件变更，已保留加密恢复记录。";
struct Change {
    file: String,
    before: Option<String>,
    after: Option<String>,
}
impl Change {
    fn new(name: &str, before: Option<String>, after: Option<String>) -> Self {
        Self {
            file: name.to_owned(),
            before,
            after,
        }
    }
}
impl Core {
    pub fn recover_switch(&mut self, interactive: bool) -> Result<()> {
        let file = self.store.root.join("switch.pending");
        let Some(cipher) = read(&file)? else {
            return Ok(());
        };
        let saved: V = serde_json::from_str(&self.store.unseal(&cipher)?)?;
        if saved["home"] != json!(self.store.home)
            || !saved["id"].is_string()
            || saved["version"] != 1
        {
            return Err(BAD.into());
        }
        if self.store.index["switchCommit"] != saved["id"] {
            let mut conflicts = vec![];
            let mut checked = false;
            for entry in saved["entries"].as_array().ok_or(BAD)?.iter().rev() {
                let name = text(&entry["name"]);
                if !matches!(
                    name,
                    PROJECT | ".codex-global-state.json.bak" | "auth.json" | "installation_id"
                ) || !matches!(entry.get("before"), Some(V::String(_) | V::Null))
                {
                    return Err(BAD.into());
                }
                let path = self.store.home.join(name);
                let current = read(&path)?;
                let before = entry["before"].as_str();
                if current.as_deref() == before {
                    continue;
                }
                if current.as_deref().map(hash) != entry["afterHash"].as_str().map(String::from) {
                    conflicts.push(name);
                    continue;
                }
                if !checked {
                    self.stopped()?;
                    checked = true
                }
                if read(&path)? != current {
                    return Err(BAD.into());
                }
                replace(&path, before)?;
            }
            if !conflicts.is_empty() {
                if !interactive
                    || !self.confirm(
                        "上次切换中断，部分文件已被其他程序修改。",
                        &conflicts.join(", "),
                        "保留修改并继续",
                    )?
                {
                    return Err(BAD.into());
                }
                let dest = self
                    .store
                    .root
                    .join(format!("switch-conflict-{}.encrypted", uuid()));
                crate::data::retry_file_op(|| fs::rename(&file, &dest))?;
                return Ok(());
            }
        }
        crate::data::retry_file_op(|| fs::remove_file(&file))?;
        Ok(())
    }
    fn apply(&mut self, changes: Vec<Change>, mut index: V) -> Result<()> {
        self.store.writable()?;
        let journal = self.store.root.join("switch.pending");
        if journal.try_exists()? {
            return Err(BAD.into());
        }
        let id = uuid();
        let entries:Vec<_>=changes.iter().map(|c|json!({"name":c.file,"before":c.before,"afterHash":c.after.as_deref().map(hash)})).collect();
        let cipher = self.store.seal(
            &json!({"version":1,"id":id,"home":self.store.home,"entries":entries}).to_string(),
        )?;
        self.stopped()?;
        for c in &changes {
            if read(&self.store.home.join(&c.file))? != c.before {
                return Err("切换期间文件已变更，已停止切换。".into());
            }
        }
        atomic(&journal, &cipher)?;
        let result = (|| {
            self.stopped()?;
            for c in &changes {
                let path = self.store.home.join(&c.file);
                if read(&path)? != c.before {
                    return Err("切换期间文件已变更。".into());
                }
                replace(&path, c.after.as_deref())?;
            }
            for c in &changes {
                if read(&self.store.home.join(&c.file))? != c.after {
                    return Err("切换期间文件已变更。".into());
                }
            }
            index["switchCommit"] = json!(id);
            self.store.edit(|dest| {
                *dest = index;
                Ok(())
            })
        })();
        if result.is_err() {
            if self.recover_switch(false).is_err() {
                self.store.blocked = true;
                return Err(BAD.into());
            }
            return result;
        }
        if crate::data::retry_file_op(|| fs::remove_file(&journal)).is_err() {
            self.store.blocked = true;
            return Err("已提交切换，恢复日志清理失败，请重新启动。".into());
        }
        Ok(())
    }
    pub fn switch(&mut self, id: &str, restart: bool, automatic: bool) -> Result<bool> {
        self.store.writable()?;
        let target = self.store.saved(id)?;
        let i = self.store.pos(id)?;
        let auto_source = text(&self.recovery.journal["pending"]["sourceId"]).to_string();
        if automatic {
            self.automatic_stop(&auto_source)?;
            self.assert_active(&auto_source)?
        } else if restart {
            if !self.stop_client(true)? {
                return Ok(false);
            }
        } else {
            self.stopped()?
        }
        self.store.configure()?;
        // Codex can rotate tokens as it exits. Snapshot the final file, not a cached view.
        let raw = read(&self.store.home.join("auth.json"))?;
        let source = raw.clone().and_then(|s| Auth::parse(s).ok());
        let src = source.as_ref().and_then(|a| self.store.find(&a.key()));
        if let Some(s) = &raw {
            self.store.backup("before-switch", s)?
        }
        if let (Some(n), Some(a)) = (src, source.as_ref()) {
            if self.store.rows()[n]["authFingerprint"] != hash(&a.raw) {
                self.store.sync(None)?;
            }
        }
        if automatic {
            self.assert_active(&auto_source)?;
        }
        self.store.installations(src);
        let mut changes = vec![];
        let mut project_receipt = V::Null;
        if let Some(old) = read(&self.store.home.join(PROJECT))? {
            let next = projects::change(
                &old,
                source.as_ref().map_or(&V::Null, |a| &a.identity),
                &target.identity,
                &self.store.index["projectReceipt"],
            )?;
            if !restart && source.is_some() {
                project_receipt =
                    projects::receipt(next.as_deref().unwrap_or(&old), &target.identity);
            }
            if let Some(next) = next {
                self.store.backup("project", &old)?;
                let bak = format!("{PROJECT}.bak");
                changes.push(Change::new(
                    &bak,
                    read(&self.store.home.join(&bak))?,
                    Some(next.clone()),
                ));
                changes.push(Change::new(PROJECT, Some(old), Some(next)));
            }
        }
        let dest = if src == Some(i) {
            raw.clone()
        } else {
            Some(target.raw)
        };
        changes.push(Change::new("auth.json", raw, dest));
        changes.push(Change::new(
            "installation_id",
            read(&self.store.home.join("installation_id"))?,
            Some(text(&self.store.rows()[i]["installationId"]).to_string()),
        ));
        let mut idx = self.store.index.clone();
        idx["activeAccountId"] = json!(id);
        idx["projectReceipt"] = project_receipt;
        idx["accounts"][i]["lastSwitchedAt"] = now();
        idx["accounts"][i]["updatedAt"] = now();
        if automatic {
            self.assert_active(&auto_source)?;
        }
        self.apply(changes, idx)?;
        self.changed();
        if restart {
            self.start_client()
                .map_err(|_| "账号已切换，但重启 Codex 失败。")?;
        }
        Ok(true)
    }
    pub fn remove_or_reauth(
        &mut self,
        id: &str,
        reauth: bool,
        confirmed_active: bool,
    ) -> Result<()> {
        let pos = self.store.pos(id)?;
        let row = self.store.rows()[pos].clone();
        let k = key(&row["identity"]);
        let active = self.store.current().is_ok_and(|a| a.key() == k);
        if active != confirmed_active {
            return Err("当前登录已改变，已停止操作。".into());
        }
        if reauth && !active {
            return self.begin_login("", Some(id.to_owned()), false).map(|_| ());
        }
        self.store.writable()?;
        let mut changes = vec![];
        if active {
            self.stop_client(false)?;
            self.stopped()?;
            if reauth {
                self.store.configure()?
            }
            let raw = read(&self.store.home.join("auth.json"))?;
            if raw
                .as_ref()
                .is_some_and(|s| !Auth::parse(s.clone()).is_ok_and(|a| a.key() == k))
                || active && raw.is_none()
            {
                return Err("当前登录已改变，已停止操作。".into());
            }
            if let Some(s) = raw {
                self.store.backup("before-logout", &s)?;
                changes.push(Change::new("auth.json", Some(s), None))
            }
        } else if self.store.current().is_ok_and(|a| a.key() == k) {
            return Err("当前登录已改变，已取消删除。".into());
        }
        let mut idx = self.store.index.clone();
        if reauth {
            let r = &mut idx["accounts"][pos];
            r["needsReauth"] = json!(true);
            r["reauthReason"] = json!("已清除当前本地登录，请在 Codex App 完成官方登录。");
            r["reauthMarkedAt"] = now();
            r["lastReauthStartedAt"] = now();
            idx["activeAccountId"] = json!(id);
        } else {
            idx["accounts"].as_array_mut().unwrap().remove(pos);
            if idx["activeAccountId"] == id {
                idx["activeAccountId"] = V::Null
            }
            let deleted = idx["deletedIdentityKeys"].as_array_mut().ok_or(BAD)?;
            if !deleted.contains(&json!(k)) {
                deleted.push(json!(k))
            }
        }
        if active {
            self.apply(changes, idx)?
        } else {
            self.store.edit(|v| {
                *v = idx;
                Ok(())
            })?
        }
        if !reauth {
            replace(&self.store.blob(id), None)?
        }
        if active {
            self.start_client()?;
        }
        Ok(())
    }
}
