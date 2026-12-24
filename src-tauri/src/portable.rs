use crate::{
    antigravity::{cred, vault},
    auth::*,
    crypto,
    data::{limited, string},
    engine::Core,
    store::{atomic, read, EXT},
    Result,
};
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::{Path, PathBuf},
};
use uuid::Uuid;
pub struct Selection {
    pub id: String,
    files: Vec<String>,
}
fn password(p: &str) -> Result<()> {
    if !(10..=1024).contains(&p.encode_utf16().count()) {
        return Err("迁移密码须为 10～1024 个字符。".into());
    }
    Ok(())
}
fn encode(a: &Auth, name: &str, p: &str) -> Result<String> {
    if a.raw.len() > 256 * 1024 {
        return Err("迁移文件中的账号数据过大。".into());
    }
    let label: String = name.chars().take(100).collect();
    Ok(string(&crypto::portable(
        true,
        &json!({"auth":a.raw,"displayName":label}),
        p,
    )?)?
    .to_string())
}
// Keep legacy Codex envelopes unchanged. The provider discriminator for a
// Google account lives inside the authenticated, password-encrypted payload.
fn encode_gravity(row: &vault::VaultAccount, cipher: &crypto::Vault, p: &str) -> Result<String> {
    let login = vault::decrypt_credentials(row, cipher)?;
    let payload = json!({"provider":"antigravity","auth":login.contents.as_str(),
        "displayName":row.display_name, "email":row.email, "subject":row.subject, "tier":row.tier});
    Ok(string(&crypto::portable(true, &payload, p)?)?.to_owned())
}

// The CLI's token file may omit the identity obtained during Google login.
// Accept missing fields from older exports, never override conflicting claims.
fn decode_gravity(data: &V) -> Result<cred::NativeCredential> {
    let mut login = cred::parse_native_credential(string(&data["auth"])?)?;
    let field = |key: &str| -> Result<Option<String>> {
        if data[key].is_null() {
            return Ok(None);
        }
        let value = string(&data[key])?;
        if value.trim().is_empty() || value.len() > 320 || value.chars().any(char::is_control) {
            return Err("迁移文件中的账号数据无效。".into());
        }
        Ok(Some(value.to_owned()))
    };
    if let Some(email) = field("email")? {
        if !cred::is_display_email(&email)
            || login
                .best_email()
                .is_some_and(|v| !v.eq_ignore_ascii_case(&email))
        {
            return Err("凭据与索引身份不一致。".into());
        }
        login.display_email = Some(email);
    }
    if let Some(subject) = field("subject")? {
        if login.subject().is_some_and(|v| v != subject) {
            return Err("凭据与索引身份不一致。".into());
        }
        login.identity = Some(cred::GoogleIdentity {
            subject,
            email: login.best_email().map(str::to_owned),
        });
    }
    login.tier = login.tier.or(field("tier")?);
    Ok(login)
}

struct GravityImport {
    root: PathBuf,
    original: vault::AccountVault,
    next: vault::AccountVault,
}

impl GravityImport {
    fn prepare(
        root: PathBuf,
        original: vault::AccountVault,
        cipher: &crypto::Vault,
        items: Vec<(cred::NativeCredential, String)>,
    ) -> Result<Self> {
        let mut next = original.clone();
        for (credential, name) in items {
            if let Some(i) = vault::find_matching(&next, &credential) {
                // Never put an exported snapshot over a local, possibly refreshed login.
                if i >= original.accounts.len()
                    && next.accounts[i].content_hash.as_ref() != Some(&credential.content_hash)
                {
                    return Err("同一账号包含不同凭证，请仅选择一份。".into());
                }
                continue;
            }
            // Legacy exports sometimes only carried a long auto-generated
            // email label. Preserve it for display, never as identity proof.
            let legacy_email = credential.best_email().is_none()
                && name.chars().count() > 48
                && cred::is_display_email(&name);
            let label = if legacy_email || credential.best_email() == Some(&name) {
                None
            } else {
                Some(name.as_str())
            };
            let (id, _) =
                vault::upsert_account(&mut next, cipher, &credential, label, None, None, false)?;
            let row = next
                .accounts
                .iter_mut()
                .find(|row| row.id == id)
                .ok_or("迁移校验失败。")?;
            if legacy_email {
                row.display_name = name;
            }
            if vault::decrypt_credentials(row, cipher)?.content_hash != credential.content_hash {
                return Err("迁移校验失败。".into());
            }
        }
        Ok(Self {
            root,
            original,
            next,
        })
    }

    fn count(&self) -> usize {
        self.next.accounts.len() - self.original.accounts.len()
    }
}

fn inherit_settings(settings: &mut V, old: &V) {
    // Keep system login registration separate, and never replay old recovery jobs.
    if matches!(text(&old["language"]), "zh-CN" | "en") {
        settings["language"] = old["language"].clone();
    }
    for k in [
        "restartAfterSwitch",
        "resumeOnSwitch",
        "autoRefreshQuota",
        "tokenKeepAlive",
        "autoSwitchOnLimit",
        "autoResetOnWeeklyLimit",
    ] {
        if old[k].is_boolean() {
            settings[k] = old[k].clone();
        }
    }
    if settings["autoSwitchOnLimit"] == true {
        settings["autoSwitchEnabledAt"] = json!(ms());
    }
    if old["autoSwitchCountdownSeconds"]
        .as_u64()
        .is_some_and(|v| v <= 300)
    {
        settings["autoSwitchCountdownSeconds"] = old["autoSwitchCountdownSeconds"].clone();
    }
    for k in ["widgetBounds", "recoveryCountdownPosition"] {
        if old[k].is_object() && ["x", "y"].iter().all(|p| old[k][p].is_number()) {
            settings[k] = select(&old[k], &["x", "y", "width", "height"]);
        }
    }
}
impl Core {
    pub fn export(&mut self, p: &str, scope: &str) -> Result<V> {
        password(p)?;
        let all = match scope {
            "current" => false,
            "gravity" | "codex" | "all" => true,
            _ => return Err("参数格式错误。".into()),
        };
        let date = chrono::Utc::now().date_naive();
        let pick = if all {
            json!([
                "directory",
                self.tr("导出全部账号凭证", "Export all credentials")
            ])
        } else {
            json!([
                "save",
                self.tr("导出当前账号凭证", "Export current credentials"),
                format!("CapySwitch-account-{date}.codingauth")
            ])
        };
        let choice = self.dialog("pick", pick)?;
        if choice["canceled"] == true {
            return Ok(json!({"canceled":true}));
        }
        self.write_export(p, scope, &choice)
    }

    fn write_export(&mut self, p: &str, scope: &str, choice: &V) -> Result<V> {
        let date = chrono::Utc::now().date_naive();
        let live = if scope == "gravity" {
            None
        } else {
            read(&self.store.home.join("auth.json"))?
                .map(Auth::parse)
                .transpose()?
        };
        if scope == "current" {
            let a = live.ok_or("未检测到当前登录。")?;
            let mut path = string(&choice["filePath"])?.to_string();
            let append_extension = !path.to_lowercase().ends_with(".codingauth");
            if append_extension {
                path.push_str(".codingauth")
            }
            let name = self
                .store
                .find(&a.key())
                .map(|i| self.store.rows()[i]["displayName"].clone())
                .unwrap_or_else(|| a.label(""));
            let encoded = encode(&a, text(&name), p)?;
            if append_extension {
                // The save dialog never confirmed overwriting the suffixed path.
                use std::io::Write;
                let path = Path::new(&path);
                let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("路径无效")?)?;
                temp.write_all(encoded.as_bytes())?;
                temp.as_file().sync_all()?;
                if let Err(e) = temp.persist_noclobber(path) {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        return Err("同名凭证文件已存在，请选择其他文件名。".into());
                    }
                    return Err(e.error.into());
                }
            } else {
                atomic(Path::new(&path), &encoded)?;
            }
            return Ok(json!({"canceled":false}));
        }
        let mut files = vec![];
        if scope != "gravity" {
            let mut seen = HashSet::new();
            for row in self.store.rows().to_vec() {
                let k = key(&row["identity"]);
                if !seen.insert(k.clone()) {
                    continue;
                }
                let stored;
                let auth = if let Some(a) = live.as_ref().filter(|a| a.key() == k) {
                    a
                } else {
                    stored = self.store.saved(text(&row["id"]))?;
                    &stored
                };
                let name = text(&row["displayName"]);
                files.push(("Codex", encode(auth, name, p)?))
            }
            if let Some(a) = live.filter(|a| !seen.contains(&a.key())) {
                files.push(("Codex", encode(&a, text(&a.label("")), p)?))
            }
        }
        let codex_count = files.len();
        if scope == "gravity" || scope == "all" {
            let accounts = vault::load(&self.gravity_storage_dir()?)?.accounts;
            if !accounts.is_empty() {
                let cipher = self.store.vault(true)?;
                for row in accounts {
                    files.push(("Antigravity", encode_gravity(&row, cipher, p)?));
                }
            }
        }
        if files.is_empty() {
            return Err("暂无可导出的账号。".into());
        }
        let dir = tempfile::Builder::new()
            .prefix(&format!("CapySwitch-accounts-{date}-"))
            .tempdir_in(string(&choice["filePaths"][0])?)?;
        // Account names and emails belong inside the encrypted payload.
        for (i, (provider, s)) in files.iter().enumerate() {
            atomic(
                &dir.path()
                    .join(format!("{:03}-{provider}.codingauth", i + 1)),
                s,
            )?;
        }
        let _ = dir.keep();
        Ok(
            json!({"canceled":false,"count":files.len(),"codexCount":codex_count,
            "gravityCount":files.len()-codex_count}),
        )
    }
    pub fn select_files(&mut self) -> Result<V> {
        self.selection = None;
        let pick = self.dialog(
            "pick",
            json!([
                "files",
                self.tr("导入加密凭证", "Import encrypted credentials")
            ]),
        )?;
        if pick["canceled"] == true {
            return Ok(json!({"canceled":true}));
        }
        let paths = pick["filePaths"].as_array().ok_or("未选择文件。")?;
        if paths.is_empty() || paths.len() > 100 {
            return Err("一次最多选择 100 个凭证文件。".into());
        }
        let mut files = vec![];
        let mut names = vec![];
        for path in paths {
            let p = Path::new(string(path)?);
            let f = File::open(p)?;
            if !f.metadata()?.is_file() {
                return Err("请选择有效文件。".into());
            }
            files.push(
                String::from_utf8(limited(f, 1024 * 1024)?).map_err(|_| "迁移文件格式无效。")?,
            );
            names.push(p.file_name().and_then(|s| s.to_str()).unwrap_or(""))
        }
        let id = uuid();
        let result = json!({"canceled":false,"selectionId":id,"count":names.len(),"names":names});
        self.selection = Some(Selection { id, files });
        Ok(result)
    }
    pub fn import_files(&mut self, p: &str, id: &str) -> Result<V> {
        password(p)?;
        self.store.writable()?;
        let files = &self
            .selection
            .as_ref()
            .filter(|s| s.id == id)
            .ok_or("请先选择要导入的凭证文件。")?
            .files;
        let mut unique = HashMap::new();
        let mut items = vec![];
        let mut gravity = vec![];
        for s in files {
            let data = crypto::portable(false, &json!(s), p)?;
            let name = string(&data["displayName"])?;
            let raw = string(&data["auth"])?;
            if data["provider"] == "antigravity" {
                gravity.push((decode_gravity(&data)?, name.to_owned()));
                continue;
            }
            if !data["provider"].is_null() && data["provider"] != "codex" {
                return Err("迁移文件格式无效。".into());
            }
            if raw.len() > 256 * 1024 || name.encode_utf16().count() > 200 {
                return Err("迁移文件中的账号数据无效。".into());
            }
            let a = Auth::parse(raw.to_owned())?;
            if let Some(v) = unique.insert(a.key(), hash(raw)) {
                if v != hash(raw) {
                    return Err("同一账号包含不同凭证，请仅选择一份。".into());
                }
                continue;
            }
            items.push((a, name.to_owned()))
        }
        let gravity_count = gravity.len();
        let staged = if gravity.is_empty() {
            None
        } else {
            if self.gravity_flow.busy()
                || self.gravity_auto.counting()
                || self.gravity_usage_job.is_some()
            {
                return Err("登录或额度刷新中，请稍后再试。".into());
            }
            let root = self.gravity_storage_dir()?;
            let original = vault::load(&root)?;
            let cipher = self.store.vault(!original.accounts.is_empty())?;
            Some(GravityImport::prepare(root, original, cipher, gravity)?)
        };
        let added = staged.as_ref().map_or(0, GravityImport::count);
        let path = self.store.home.join("auth.json");
        let original = if items.is_empty() { None } else { read(&path)? };
        let current = original
            .clone()
            .map(Auth::parse)
            .transpose()?
            .map(|a| a.key());
        let mut batch = vec![];
        let mut skipped = gravity_count - added;
        let mut updates = 0;
        let mut risks = 0;
        for (a, name) in items {
            let mut risk = false;
            if let Some(i) = self.store.find(&a.key()) {
                if current.as_ref() == Some(&a.key()) {
                    skipped += 1;
                    continue;
                }
                let id = self.store.rows()[i]["id"].clone();
                let prev = self.store.saved(text(&id))?;
                let before = time(&prev.parsed["last_refresh"]);
                let after = time(&a.parsed["last_refresh"]);
                risk =
                    prev.parsed["tokens"] != a.parsed["tokens"] && (before == 0 || after <= before);
                risks += usize::from(risk);
                updates += 1;
            }
            batch.push((a, name, false, risk))
        }
        if updates > 0
            && !self.confirm(
                self.tr("更新已保存的账号", "Update saved accounts"),
                &format!(
                    "{} {updates}\n{} {risks}",
                    self.tr("覆盖凭证", "Replace credentials"),
                    self.tr(
                        "较旧或无法确认新旧，需重新登录",
                        "Old or uncertain credentials requiring sign-in"
                    )
                ),
                self.tr("继续导入", "Continue import"),
            )?
        {
            return Ok(json!({"canceled":true}));
        }
        if !batch.is_empty() && read(&path)? != original {
            return Err("当前登录已改变，请重新导入。".into());
        }
        let n = batch.len() + added;
        let staged = staged.filter(|plan| plan.count() > 0);
        if batch.is_empty() {
            if let Some(plan) = &staged {
                vault::save(&plan.root, &plan.next)?;
            }
        } else {
            // Stage both providers before committing the Codex index. If that
            // final commit fails, restore the previous Antigravity snapshot too.
            let mut committed = false;
            let result = self.store.save_batch_with(batch, false, |_| {
                if let Some(plan) = &staged {
                    vault::save(&plan.root, &plan.next)?;
                    committed = true;
                }
                Ok(())
            });
            if let Err(e) = result {
                if let Some(plan) = staged.as_ref().filter(|_| committed) {
                    vault::save(&plan.root, &plan.original)?;
                }
                return Err(e);
            }
        }
        self.selection = None;
        if added > 0 {
            let _ = self.poll_gravity_identity();
            self.emit_gravity_changed();
        }
        self.changed();
        Ok(
            json!({"canceled":false,"importedCount":n,"codexCount":n-added,"gravityCount":added,
            "skippedCount":skipped,"alreadyActive":n==0&&skipped>0,"snapshot":self.state(false)}),
        )
    }

    fn legacy_codexauth_dir(&self) -> PathBuf {
        self.store.profile.app_data.join("codex-auth-switcher")
    }

    fn read_legacy_codexauth_index(&self) -> Result<V> {
        let path = self.legacy_codexauth_dir().join("accounts.json");
        if !path.symlink_metadata()?.is_file() {
            return Err("旧版账号索引无效。".into());
        }
        let bytes = limited(File::open(path)?, 16 * 1024 * 1024)?;
        let index: V = serde_json::from_slice(&bytes)?;
        if index["version"] != 1 || !index["accounts"].is_array() {
            return Err("旧版账号索引无效。".into());
        }
        Ok(index)
    }

    pub fn legacy_codexauth_info(&self) -> V {
        let Ok(index) = self.read_legacy_codexauth_index() else {
            return if self.legacy_codexauth_dir().join("accounts.json").exists() {
                json!({"available":true,"invalid":true})
            } else {
                V::Null
            };
        };
        let rows = index["accounts"].as_array().unwrap();
        if rows.is_empty() {
            return V::Null;
        }
        let known: HashSet<_> = self
            .store
            .rows()
            .iter()
            .map(|r| key(&r["identity"]))
            .collect();
        let current = self.store.current().ok().map(|a| a.key());
        let mut seen = HashSet::new();
        let mut new_count = 0;
        let mut active = false;
        for row in rows {
            let k = key(&row["identity"]);
            if !k.is_empty() && !seen.insert(k.clone()) {
                continue;
            }
            if current.as_ref() == Some(&k) {
                active = true;
            } else if !known.contains(&k) {
                new_count += 1;
            }
        }
        let report = &self.store.index["codexAuthMigration"];
        json!({"available":true,"count":rows.len(),"newCount":new_count,"hasCurrent":active,
            "completed":report["completed"]==true,"failedCount":report["failedCount"],
            "autoSwitch":index["settings"]["autoSwitchOnLimit"]==true,
            "launchAtLogin":index["settings"]["launchAtLogin"]==true})
    }

    pub fn import_codexauth(&mut self) -> Result<V> {
        self.import_codexauth_with_vault(None)
    }

    fn import_codexauth_with_vault(&mut self, override_vault: Option<crypto::Vault>) -> Result<V> {
        if self.login.busy() || self.recovery.counting() || self.gravity_auto.counting() {
            return Err("请先完成或取消登录和自动切换。".into());
        }
        let index = self
            .read_legacy_codexauth_index()
            .map_err(|_| "旧版账号索引无法读取，请在 CodexAuth 中检查后重试。")?;
        let rows = index["accounts"].as_array().unwrap();
        if rows.is_empty() {
            return Err("未在本机找到可导入的原版 CodexAuth 账号。".into());
        }
        let dir = self.legacy_codexauth_dir().join("accounts");
        let legacy_vault = match override_vault {
            Some(v) => v,
            None => {
                if self.store.profile.isolated && cfg!(target_os = "macos") {
                    return Err("开发环境禁止使用真实钥匙串。".into());
                }
                crypto::Vault::open_legacy_codexauth()?
            }
        };
        let path = self.store.home.join("auth.json");
        let original = read(&path)?;
        let mut live = original.clone().map(Auth::parse).transpose()?;
        let current = live.as_ref().map(Auth::key);
        let first = self.store.index["codexAuthMigration"].is_null();
        let fresh = first
            && self
                .store
                .rows()
                .iter()
                .all(|r| Some(key(&r["identity"])) == current);
        let preserve_order = fresh
            || (self.store.index["codexAuthMigration"]["restoreOrder"] == true
                && self.store.index["codexAuthMigration"]["completed"] == false);
        let mut seen = HashSet::new();
        let mut batch = Vec::new();
        let mut meta = HashMap::new();
        let mut order = HashMap::new();
        let mut skipped = 0;
        let mut failed = Vec::new();
        let mut imported = 0;
        let mut kept_current = false;
        let mut needs_reauth = 0;
        for (pos, row) in rows.iter().enumerate() {
            let id = text(&row["id"]);
            let expected = key(&row["identity"]);
            let name: String = text(&row["displayName"]).trim().chars().take(100).collect();
            let load = || -> Result<Auth> {
                if id.len() != 36 || Uuid::parse_str(id).is_err() {
                    return Err("旧版账号标识无效。".into());
                }
                let blob = dir.join(format!("{id}.{EXT}"));
                if !blob.symlink_metadata()?.is_file() {
                    return Err("旧版凭证无效。".into());
                }
                let bytes = limited(File::open(blob)?, 1024 * 1024)?;
                let enc = std::str::from_utf8(&bytes).map_err(|_| "旧版凭证无效。")?;
                let a = Auth::parse(legacy_vault.unprotect(enc)?)?;
                if !expected.is_empty() && a.key() != expected {
                    return Err("凭据与索引身份不一致。".into());
                }
                Ok(a)
            };
            let Ok(old) = load() else {
                failed.push(json!({"position":pos+1,"displayName":name}));
                continue;
            };
            let k = old.key();
            if !seen.insert(k.clone()) {
                skipped += 1;
                continue;
            }
            order.insert(k.clone(), pos);
            let exists = self.store.find(&k);
            let is_live = current.as_ref() == Some(&k);
            // An existing CapySwitch login always wins. Replaying a previous
            // import must never replace a token that has since rotated.
            if is_live {
                kept_current = true;
                let a = live.take().ok_or("当前登录已改变，请重新导入。")?;
                let unchanged = a.parsed["tokens"] == old.parsed["tokens"];
                if exists.is_none_or(|i| self.store.rows()[i]["authFingerprint"] != hash(&a.raw)) {
                    batch.push((a, String::new(), !unchanged, false));
                }
                if !unchanged && (first || exists.is_none()) {
                    let mut clean = row.clone();
                    drop_keys(
                        &mut clean,
                        &[
                            "needsReauth",
                            "reauthMarkedAt",
                            "reauthReason",
                            "onlineQuotaStatus",
                        ],
                    );
                    meta.insert(k.clone(), clean);
                }
                skipped += 1;
            } else if exists.is_some() {
                skipped += 1;
                continue;
            } else {
                batch.push((old, name, false, false));
                imported += 1;
            }
            if exists.is_none() || (first && is_live) {
                meta.entry(k).or_insert_with(|| row.clone());
            }
        }
        if read(&path)? != original || self.read_legacy_codexauth_index()? != index {
            return Err("当前登录已改变，请重新导入。".into());
        }
        if !seen.is_empty() {
            self.store.save_batch_with(batch, false, |store| {
                let mut reserved: HashSet<Uuid> = store
                    .rows()
                    .iter()
                    .filter(|r| !meta.contains_key(&key(&r["identity"])))
                    .filter_map(|r| Uuid::parse_str(text(&r["installationId"])).ok())
                    .collect();
                for row in store.rows_mut() {
                    let k = key(&row["identity"]);
                    let Some(old) = meta.get(&k) else { continue };
                    if !text(&old["displayName"]).trim().is_empty()
                        && (row["displayName"] == row["identity"]["email"]
                            || text(&row["displayName"]).is_empty())
                    {
                        row["displayName"] = json!(text(&old["displayName"])
                            .chars()
                            .take(100)
                            .collect::<String>());
                    }
                    if let Ok(id) = Uuid::parse_str(text(&old["installationId"])) {
                        if !id.is_nil() && reserved.insert(id) {
                            row["installationId"] = json!(id.to_string());
                        }
                    }
                    for field in [
                        "quotaSnapshot",
                        "quotaSnapshotUpdatedAt",
                        "subscription",
                        "onlineQuotaStatus",
                        "needsReauth",
                        "reauthReason",
                        "reauthMarkedAt",
                        "lastSwitchedAt",
                    ] {
                        if row[field].is_null() && !old[field].is_null() {
                            row[field] = old[field].clone();
                        }
                    }
                }
                if preserve_order {
                    store.rows_mut().sort_by_key(|r| {
                        order
                            .get(&key(&r["identity"]))
                            .copied()
                            .unwrap_or(usize::MAX)
                    });
                }
                if fresh {
                    inherit_settings(&mut store.index["settings"], &index["settings"]);
                }
                if let Some(i) = current.as_ref().and_then(|k| store.find(k)) {
                    store.index["activeAccountId"] = store.rows()[i]["id"].clone();
                }
                for k in &seen {
                    let i = store.find(k).ok_or("迁移校验失败。")?;
                    let id = text(&store.rows()[i]["id"]).to_owned();
                    let check = store.saved(&id)?;
                    if hash(&check.raw) != store.rows()[i]["authFingerprint"] {
                        return Err("迁移校验失败。".into());
                    }
                    if store.rows()[i]["needsReauth"] == true {
                        needs_reauth += 1;
                    }
                }
                if read(&path)? != original {
                    return Err("当前登录已改变，请重新导入。".into());
                }
                store.index["codexAuthMigration"] =
                    json!({"completed":failed.is_empty(),"restoreOrder":preserve_order && !failed.is_empty(),"failedCount":failed.len(),"at":now()});
                Ok(())
            })?;
            self.changed();
        }
        Ok(
            json!({"canceled":false,"importedCount":imported,"skippedCount":skipped,
            "failedCount":failed.len(),"failures":failed,"needsReauthCount":needs_reauth,
            "keptCurrent":kept_current,"alreadyImported":imported==0&&skipped>0&&failed.is_empty(),
            "snapshot":self.state(false)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Profile;
    use std::sync::{atomic::AtomicU64, mpsc, Arc};

    fn test_vault(secret: &[u8]) -> crypto::Vault {
        #[cfg(target_os = "macos")]
        {
            crypto::Vault::from_secret(secret).unwrap()
        }
        #[cfg(windows)]
        {
            let _ = secret;
            crypto::Vault::open(false).unwrap()
        }
    }

    #[test]
    fn portable_gravity_long_email_does_not_turn_a_label_into_an_identity() {
        let name = format!("{}@example.com", "a".repeat(50));
        let raw = r#"{"access_token":"test","refresh_token":"demo-refresh"}"#;
        let cipher = test_vault(b"portable-long-email");
        for email in [None, Some(name.clone())] {
            let login = decode_gravity(&json!({"auth":raw,"email":email})).unwrap();
            let batch = GravityImport::prepare(
                PathBuf::new(),
                vault::AccountVault::default(),
                &cipher,
                vec![(login, name.clone())],
            )
            .unwrap();
            assert_eq!(batch.next.accounts[0].display_name, name);
            assert_eq!(batch.next.accounts[0].email, email);
        }
        let different = r#"{"access_token":"test","id_token_email":"other@example.com"}"#;
        assert!(decode_gravity(&json!({"auth":different,"email":name})).is_err());
    }

    #[test]
    fn portable_mixed_batch_preserves_existing_sessions_and_rejects_bad_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let (tx, _rx) = mpsc::channel();
            let profile = Profile {
                app_data: tmp.path().join(name),
                home: tmp.path().join(name).join("home"),
                isolated: true,
                verify: false,
                vault: Some(test_vault(name.as_bytes())),
            };
            crate::data::mkdir(&profile.home).unwrap();
            let mut c = Core::new(None, profile, tx, Arc::new(AtomicU64::new(0)));
            c.store.open().unwrap();
            c
        };
        let password = "test-password-42";
        let mut src = make("source");
        let mut dest = make("destination");
        let prior = src.store.home.join("keep.codingauth");
        std::fs::write(&prior, "previous").unwrap();
        std::fs::write(
            src.store.home.join("auth.json"),
            crate::tests::auth("source"),
        )
        .unwrap();
        let choice = json!({"filePath":src.store.home.join("keep")});
        assert!(src.write_export(password, "current", &choice).is_err());
        assert_eq!(std::fs::read_to_string(prior).unwrap(), "previous");
        let login = cred::parse_native_credential(r#"{"access_token":"demo-secret","refresh_token":"demo-refresh","id_token_email":"alice@example.com"}"#).unwrap();
        let mut accounts = vault::AccountVault::default();
        vault::upsert_account(
            &mut accounts,
            src.store.vault(false).unwrap(),
            &login,
            Some("test-label"),
            None,
            None,
            true,
        )
        .unwrap();
        accounts.accounts[0].subject = Some("verified-at-login".into());
        accounts.accounts[0].tier = Some("test-tier".into());
        vault::save(&src.gravity_storage_dir().unwrap(), &accounts).unwrap();
        std::fs::write(
            src.store.home.join("auth.json"),
            crate::tests::auth("source"),
        )
        .unwrap();
        let active = crate::tests::auth("local");
        let path = dest.store.home.join("auth.json");
        std::fs::write(&path, &active).unwrap();
        let exports = tmp.path().join("out");
        std::fs::create_dir(&exports).unwrap();
        let counts = src
            .write_export(password, "all", &json!({"filePaths":[exports]}))
            .unwrap();
        assert_eq!(counts["codexCount"], 1);
        assert_eq!(counts["gravityCount"], 1);
        let dir = std::fs::read_dir(exports)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let files: Vec<_> = ["001-Codex", "002-Antigravity"]
            .iter()
            .map(|name| {
                let encrypted =
                    std::fs::read_to_string(dir.join(format!("{name}.codingauth"))).unwrap();
                assert!(
                    !encrypted.contains("demo-secret") && !encrypted.contains("alice@example.com")
                );
                encrypted
            })
            .collect();
        let to = dest.gravity_storage_dir().unwrap();
        let select = |files| {
            Some(Selection {
                id: "test".into(),
                files,
            })
        };
        dest.selection = select(vec![files[0].clone(), "broken".into()]);
        assert!(dest.import_files(password, "test").is_err());
        assert!(dest.store.rows().is_empty() && !to.join("vault.json").exists());
        dest.selection = select(files.clone());
        assert!(dest.import_files("wrong-password", "test").is_err());
        let report = dest.import_files(password, "test").unwrap();
        assert_eq!(report["importedCount"], 2);
        assert_eq!(dest.store.rows().len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), active);
        let mut imported = vault::load(&to).unwrap();
        assert!(imported.selected_account_id.is_none());
        let row = &mut imported.accounts[0];
        assert_eq!(row.display_name, "test-label");
        assert_eq!(row.subject.as_deref(), Some("verified-at-login"));
        assert_eq!(row.tier.as_deref(), Some("test-tier"));
        let cipher = dest.store.vault(true).unwrap();
        assert_eq!(
            vault::decrypt_credentials(row, cipher)
                .unwrap()
                .content_hash,
            login.content_hash
        );
        let rotated =
            cred::parse_native_credential(&login.contents.replace("demo-secret", "newer")).unwrap();
        assert!(vault::sync_credential(row, cipher, &rotated));
        vault::save(&to, &imported).unwrap();
        dest.selection = select(vec![files[1].clone()]);
        let report = dest.import_files(password, "test").unwrap();
        assert_eq!(report["skippedCount"], 1);
        let row = &vault::load(&to).unwrap().accounts[0];
        assert_eq!(
            row.content_hash.as_deref(),
            Some(rotated.content_hash.as_str())
        );
    }

    #[test]
    fn retry_preserves_live_session_and_migrates_metadata_once() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let app_data = tmp.path().join("app");
        let legacy = app_data.join("codex-auth-switcher");
        let vault = test_vault(b"legacy");
        std::fs::create_dir_all(legacy.join("accounts")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let a = Auth::parse(crate::tests::auth("alpha")).unwrap();
        let b = Auth::parse(crate::tests::auth("beta")).unwrap();
        let first = a.record("备用号");
        let mut live = b.record("主号");
        let installation = Uuid::new_v4().to_string();
        live["installationId"] = json!(installation);
        live["needsReauth"] = json!(true);
        let path = |r: &V| {
            legacy
                .join("accounts")
                .join(format!("{}.{EXT}", text(&r["id"])))
        };
        // The first blob belongs to the wrong identity. The second is stale.
        for r in [&first, &live] {
            std::fs::write(path(r), vault.protect(&b.raw).unwrap()).unwrap();
        }
        std::fs::write(
            legacy.join("accounts.json"),
            json!({"version":1,"accounts":[first,live],
            "settings":{"launchAtLogin":true,"autoSwitchCountdownSeconds":26,"language":"en"}})
            .to_string(),
        )
        .unwrap();
        let current = home.join("auth.json");
        let rotated = b.raw.replace("synthetic-only", "rotated");
        std::fs::write(&current, &rotated).unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut core = Core::new(
            None,
            Profile {
                app_data,
                home,
                isolated: true,
                verify: false,
                vault: Some(test_vault(b"new")),
            },
            tx,
            Arc::new(AtomicU64::new(0)),
        );
        core.store.open().unwrap();
        core.store.sync(None).unwrap();
        let report = core
            .import_codexauth_with_vault(Some(vault.clone()))
            .unwrap();
        assert_eq!(report["failedCount"], 1);
        assert_eq!(report["failures"][0]["position"], 1);
        assert_eq!(report["keptCurrent"], true);
        assert_eq!(report["needsReauthCount"], 0);
        assert_eq!(core.store.rows()[0]["displayName"], "主号");
        assert_eq!(core.store.rows()[0]["installationId"], installation);
        assert_eq!(
            core.store.index["settings"]["autoSwitchCountdownSeconds"],
            26
        );
        assert_ne!(core.store.index["settings"]["launchAtLogin"], true);
        core.store.index["settings"]["autoSwitchCountdownSeconds"] = json!(12);
        core.store.rows_mut()[0]["displayName"] = json!("edited");
        std::fs::write(path(&first), vault.protect(&a.raw).unwrap()).unwrap();
        let retry = core.import_codexauth_with_vault(Some(vault)).unwrap();
        assert_eq!(retry["importedCount"], 1);
        assert_eq!(retry["failedCount"], 0);
        assert_eq!(
            core.store.index["settings"]["autoSwitchCountdownSeconds"],
            12
        );
        assert_eq!(core.store.rows()[1]["displayName"], "edited");
        let id = text(&core.store.rows()[1]["id"]).to_owned();
        assert_eq!(core.store.index["activeAccountId"], id);
        assert_eq!(core.store.saved(&id).unwrap().raw, rotated);
        assert_eq!(std::fs::read_to_string(current).unwrap(), rotated);
        assert_eq!(core.legacy_codexauth_info()["completed"], true);
    }

    #[test]
    fn imports_legacy_codexauth_readonly_and_idempotently() {
        let tmp = tempfile::tempdir().unwrap();
        let app_data = tmp.path().join("app");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();

        let legacy_dir = app_data.join("codex-auth-switcher");
        std::fs::create_dir_all(legacy_dir.join("accounts")).unwrap();
        let legacy_vault = test_vault(b"legacy-codexauth-secret");
        let capy_vault = test_vault(b"capyswitch-new-secret");

        let auth_a = Auth::parse(crate::tests::auth("alpha")).unwrap();
        let auth_b = Auth::parse(crate::tests::auth("beta")).unwrap();
        let id_a = Uuid::new_v4().to_string();
        let id_b = Uuid::new_v4().to_string();

        let mut row_a = auth_a.record("旧主号");
        row_a["id"] = json!(id_a);
        row_a["quotaSnapshot"] = json!({"source":"online-account","checkedAt":"2026-12-14T10:00:00Z","session":{"usedPercent":15.0}});
        let mut row_b = auth_b.record("旧备用号");
        row_b["id"] = json!(id_b);

        let legacy_index = json!({"version": 1, "accounts": [row_a, row_b]}).to_string();
        let legacy_index_path = legacy_dir.join("accounts.json");
        std::fs::write(&legacy_index_path, &legacy_index).unwrap();
        std::fs::write(
            legacy_dir.join("accounts").join(format!("{id_a}.{EXT}")),
            legacy_vault.protect(&auth_a.raw).unwrap(),
        )
        .unwrap();
        std::fs::write(
            legacy_dir.join("accounts").join(format!("{id_b}.{EXT}")),
            legacy_vault.protect(&auth_b.raw).unwrap(),
        )
        .unwrap();

        let (tx, _rx) = mpsc::channel();
        let mut core = Core::new(
            None,
            Profile {
                app_data: app_data.clone(),
                home,
                isolated: true,
                verify: false,
                vault: Some(capy_vault),
            },
            tx,
            Arc::new(AtomicU64::new(0)),
        );
        core.store.open().unwrap();

        assert_eq!(core.legacy_codexauth_info()["newCount"], 2);

        let first = core
            .import_codexauth_with_vault(Some(legacy_vault.clone()))
            .unwrap();
        assert_eq!(first["importedCount"], 2);
        assert_eq!(first["skippedCount"], 0);
        assert_eq!(core.store.rows().len(), 2);
        assert_eq!(core.store.rows()[0]["displayName"], "旧主号");
        assert_eq!(
            core.store.rows()[0]["quotaSnapshot"]["session"]["usedPercent"],
            15.0
        );
        assert_eq!(core.store.rows()[1]["displayName"], "旧备用号");

        // Re-encrypted under CapySwitch's own vault and decryptable by CapySwitch.
        let saved_id = text(&core.store.rows()[0]["id"]).to_owned();
        let saved_a = core.store.saved(&saved_id).unwrap();
        assert_eq!(saved_a.raw, auth_a.raw);

        // Legacy directory remains untouched.
        assert_eq!(
            std::fs::read_to_string(&legacy_index_path).unwrap(),
            legacy_index
        );
        assert_eq!(core.legacy_codexauth_info()["newCount"], 0);
        assert_eq!(core.legacy_codexauth_info()["completed"], true);

        // Running import again is idempotent (skips identical credentials without prompting).
        let second = core
            .import_codexauth_with_vault(Some(legacy_vault))
            .unwrap();
        assert_eq!(second["importedCount"], 0);
        assert_eq!(second["skippedCount"], 2);
        assert_eq!(second["alreadyImported"], true);
    }
}
