//! Cross-platform Antigravity manager (Windows & macOS):
//! - Orca-inspired shared login switching (`agy acp --login` paste-code, native credential
//!   swap via Windows Credential Manager or macOS Keychain, encrypted vault, and silent
//!   `agy usage` quota reading).
//!
//! On Windows, legacy CoGravity profiles are read only to exclude their windows from main-app restarts.
pub mod auth_flow;
pub mod auto;
pub mod cli;
pub mod cred;
pub mod tier;
#[cfg(all(test, target_os = "macos"))]
mod usage_tests;
pub mod vault;
#[cfg(windows)]
use crate::store;
use crate::{
    auth::{ms, text},
    crypto::Vault,
    engine::{answer, Answer, Core},
    Result,
};
pub use auth_flow::{AuthFlow, GravityEvent};
pub use auto::GravityAuto;
#[cfg(windows)]
use cogravity_core as co;
#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
#[cfg(windows)]
use serde::Deserialize;
use serde_json::{json, Value as V};
#[cfg(windows)]
use std::{
    env,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use uuid::Uuid;

#[cfg(windows)]
#[derive(Deserialize, Debug)]
pub struct Space {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub archived: bool,
}

#[cfg(windows)]
fn legacy_gravity_dir() -> Result<PathBuf> {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("找不到本地应用目录。")?;
    Ok(local.join("Coding Auth").join("Antigravity"))
}

#[cfg(windows)]
fn load(root: &Path) -> Result<Vec<Space>> {
    let data = store::read(&root.join("spaces.json"))?;
    Ok(serde_json::from_str(data.as_deref().unwrap_or("[]"))?)
}

fn label(dir: &Path) -> Option<String> {
    let data = fs::read_to_string(dir.join("app_storage.json")).ok()?;
    let obj: V = serde_json::from_str(&data).ok()?;
    let name = obj["agy.onboarding.lastLoginUsername"].as_str()?.trim();
    (!name.is_empty() && name.len() <= 320 && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

#[cfg(windows)]
fn scan(root: &Path, spaces: &[Space], exe: &Path) -> co::ProcessScanSnapshot {
    let profiles = spaces
        .iter()
        .filter(|s| !s.archived)
        .map(|s| co::SpaceConfig {
            id: s.id.to_string(),
            name: s.name.clone(),
            theme_id: String::new(),
            share_skills_and_plugins: false,
            has_desktop_shortcut: false,
            last_healed_fingerprint: None,
            created_at_epoch_s: 0,
        })
        .collect::<Vec<_>>();
    co::scan_antigravity_processes(root, &profiles, Some(exe))
}

#[cfg(windows)]
fn launch_primary(exe: &Path) -> Result<()> {
    let mut cmd = Command::new(exe);
    cmd.current_dir(exe.parent().ok_or("应用目录无效。")?)
        .creation_flags(0x208)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Antigravity 启动失败，请检查安装。")?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_primary(app: &Path) -> Result<()> {
    let app_str = app.to_string_lossy().into_owned();
    crate::services::run(&json!(["/usr/bin/open", ["-a", app_str], 10000]))
        .map_err(|_| "Antigravity 启动失败，请检查安装。")?;
    Ok(())
}

fn is_primary_running(_root: &Path, exe: &Path) -> Result<bool> {
    #[cfg(windows)]
    {
        let legacy = legacy_gravity_dir()?;
        let spaces = load(&legacy)?;
        Ok(scan(&legacy, &spaces, exe).main_running)
    }
    #[cfg(target_os = "macos")]
    {
        Ok(auth_flow::is_primary_antigravity_running(exe))
    }
}

fn stop_primary(_root: &Path, exe: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let legacy = legacy_gravity_dir()?;
        let spaces = load(&legacy)?;
        auth_flow::stop_primary_antigravity(&legacy, &spaces, exe)
    }
    #[cfg(target_os = "macos")]
    {
        auth_flow::stop_primary_antigravity(exe)
    }
}

fn sync_updated_vault_credential(
    account: &mut vault::VaultAccount,
    cipher: &Vault,
    fingerprint: &str,
    updated_raw: Option<&zeroize::Zeroizing<String>>,
) -> Result<()> {
    let Some(raw) = updated_raw else {
        return Ok(());
    };
    let parsed = cred::parse_native_credential(raw)?;
    let same = match (account.subject.as_deref(), parsed.subject()) {
        (Some(a), Some(b)) => a == b,
        _ => match (account.email.as_deref(), parsed.best_email()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => account.digest == parsed.digest,
        },
    };
    if !same {
        return Err(cred::CREDENTIAL_CONFLICT.into());
    }
    if parsed.content_hash == fingerprint {
        return Ok(());
    }
    let baseline = account
        .native_baseline
        .clone()
        .unwrap_or_else(|| fingerprint.to_owned());
    let digest = account
        .native_digest
        .clone()
        .unwrap_or_else(|| account.digest.clone());
    vault::sync_credential(account, cipher, &parsed);
    if account.content_hash.as_deref() != Some(&parsed.content_hash) {
        return Err("无法保存最新凭证。".into());
    }
    account.native_baseline = Some(baseline);
    account.native_digest = Some(digest);
    Ok(())
}

// Native login verification is only needed when the desktop becomes visible
// or before an automatic switch. Never turn a background check into a dialog.
// The native engine serializes these calls. Restore the previous UI policy on drop.
#[cfg(target_os = "macos")]
fn quiet_keychain() -> Result<Option<KeychainUserInteractionLock>> {
    let denied = |_| crate::Fail::from("无法静默访问 macOS 钥匙串。");
    if SecKeychain::user_interaction_allowed().map_err(denied)? {
        Ok(Some(
            SecKeychain::disable_user_interaction().map_err(denied)?,
        ))
    } else {
        Ok(None)
    }
}

// The engine owns the probe until its private HOME has been removed.
// Joining on shutdown also lets us save any completed credential rotation.
pub struct UsageJob {
    cancel: Arc<AtomicBool>,
    worker: thread::JoinHandle<Result<cli::IsolatedUsageResult>>,
    account_id: Option<String>,
    fingerprint: String,
    active: bool,
    reply: Option<Answer>,
}

impl Core {
    pub fn stop_gravity_workers(&mut self) {
        self.gravity_plans.stop();
        self.gravity_auto.pending_refresh = None;
        self.gravity_auto.verifying = None;
        if self.gravity_flow.busy() {
            self.gravity_flow.cancel("cancelled", "已取消登录。");
        }
        if let Some(job) = self.gravity_usage_job.take() {
            job.cancel.store(true, Ordering::Release);
            if let Ok(Ok(result)) = job.worker.join() {
                if let (Some(id), Some(raw)) =
                    (job.account_id.as_deref(), result.updated_raw.as_ref())
                {
                    if let Err(err) = self.save_gravity_rotation(id, &job.fingerprint, raw) {
                        eprintln!(
                            "Could not commit pending Antigravity rotation: {}",
                            err.code
                        );
                    }
                }
            }
            answer(job.reply, Err("已取消额度查询。".into()));
        }
    }

    fn save_gravity_rotation(
        &mut self,
        id: &str,
        fingerprint: &str,
        raw: &zeroize::Zeroizing<String>,
    ) -> Result<()> {
        let root = self.gravity_root()?;
        let mut vault = vault::load(&root)?;
        let row = vault
            .accounts
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or(cred::CREDENTIAL_CONFLICT)?;
        let cipher = self.gravity_probe_cipher(false)?;
        if vault::decrypt_credentials(row, &cipher)?.content_hash != fingerprint {
            return Err(cred::CREDENTIAL_CONFLICT.into());
        }
        sync_updated_vault_credential(row, &cipher, fingerprint, Some(raw))?;
        vault::save(&root, &vault)
    }

    fn gravity_vault(&mut self, existing: bool) -> Result<Vault> {
        Ok(self.store.vault(existing)?.clone())
    }

    fn gravity_root(&self) -> Result<PathBuf> {
        if self.store.profile.isolated || self.store.profile.verify {
            return Err("隔离环境禁止操作客户端。".into());
        }
        self.gravity_storage_dir()
    }

    // Portable file operations only need the profile's account store. An
    // isolated profile must never discover or copy a real Windows vault.
    pub(crate) fn gravity_storage_dir(&self) -> Result<PathBuf> {
        let root = self.store.root.join("antigravity");
        Ok(root)
    }

    // Keep temporary CLI profiles off Windows roaming storage. The legacy
    // spaces.json and isolated desktop profiles also stay in LocalAppData.
    fn gravity_scratch(&self) -> Result<PathBuf> {
        #[cfg(windows)]
        {
            legacy_gravity_dir()
        }
        #[cfg(target_os = "macos")]
        {
            self.gravity_root()
        }
    }

    fn gravity_home(&self) -> Result<PathBuf> {
        std::env::home_dir()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "找不到用户主目录。".into())
    }

    fn resolve_gravity_exe() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            co::resolve_antigravity_exe(None).ok().filter(|p| {
                p.is_absolute()
                    && p.file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("Antigravity.exe"))
            })
        }
        #[cfg(target_os = "macos")]
        {
            let mut candidates = vec![PathBuf::from("/Applications/Antigravity.app")];
            if let Some(home) = std::env::home_dir().filter(|p| p.is_absolute()) {
                candidates.push(home.join("Applications/Antigravity.app"));
            }
            candidates
                .into_iter()
                .find(|app| app.join("Contents/MacOS/Antigravity").is_file())
        }
    }

    pub(crate) fn emit_gravity_changed(&self) {
        let _ = self.menu();
        let _ = self.ui("emit", json!(["*","state:changed",{"scope":"gravity"}]));
    }

    fn ensure_cli(&mut self, force: bool) -> cli::CliInfo {
        if force || self.gravity_cli.is_none() {
            self.gravity_cli = Some(cli::probe_cli());
        }
        self.gravity_cli.clone().unwrap_or_default()
    }

    pub fn recover_gravity_selection(&mut self, interactive: bool) -> Result<()> {
        let root = self.gravity_root()?;
        #[cfg(windows)]
        if let Err(err) = legacy_gravity_dir().and_then(|old| vault::migrate(&root, &old)) {
            // Retry next launch. Corrupt legacy data must never disable an
            // already migrated vault or modify the old files.
            eprintln!("Antigravity migration deferred: {}", err.code);
        }
        let mut vault = vault::load(&root)?;
        if vault.pending_selection.is_some() || !vault.accounts.is_empty() {
            // Existing Mac vaults predate rolling backups. Seed the mirror
            // without changing credentials, even when auto-refresh is off.
            vault::ensure_backup(&root)?;
            #[cfg(target_os = "macos")]
            if !interactive {
                // A login item can use an already authorized keychain silently.
                let _quiet = quiet_keychain()?;
                let _ = self.gravity_vault(true);
            }
            self.observe_gravity_login(&root, &mut vault, interactive)?;
            // A silent login-item launch is not a user's first denial.
            // Let the first explicit panel open attempt an interactive read.
            if !interactive
                && self
                    .gravity_auto
                    .current
                    .as_ref()
                    .is_some_and(|c| c["error"].is_string())
            {
                self.gravity_auto.current = None;
            }
        }
        Ok(())
    }

    pub fn start_gravity_watchers(&mut self) {
        if self.store.profile.isolated {
            return;
        }
        if !self.gravity_auto.probes_cleaned {
            self.gravity_auto.probes_cleaned = true;
            if let Ok(root) = self.gravity_scratch() {
                cli::cleanup_stale_probes(&root);
            }
        }
        if self.gravity_auto.watch_root_started && self.gravity_auto.watch_conv_started {
            return;
        }
        self.gravity_auto.next_watch_probe = ms() + auto::WATCH_RETRY_MS;
        let Ok(home) = self.gravity_home() else {
            return;
        };
        let ag_dir = home.join(".gemini").join("antigravity");
        if !self.gravity_auto.watch_root_started
            && ag_dir.is_dir()
            && self
                .worker("watch", json!([auto::WATCH_ROOT_ID, ag_dir, false]))
                .is_ok()
        {
            self.gravity_auto.watch_root_started = true;
        }
        let conv_dir = ag_dir.join("conversations");
        if !self.gravity_auto.watch_conv_started
            && conv_dir.is_dir()
            && self
                .worker(
                    "watch",
                    json!([auto::WATCH_CONVERSATIONS_ID, conv_dir, false]),
                )
                .is_ok()
        {
            self.gravity_auto.watch_conv_started = true;
        }
    }

    pub fn on_gravity_watch_error(&mut self, id: u64) {
        if id == auto::WATCH_ROOT_ID {
            self.gravity_auto.watch_root_started = false;
            let _ = self.worker("unwatch", json!([id]));
        } else if id == auto::WATCH_CONVERSATIONS_ID {
            self.gravity_auto.watch_conv_started = false;
            let _ = self.worker("unwatch", json!([id]));
        }
        self.gravity_auto.next_watch_probe = ms() + auto::WATCH_RETRY_MS;
    }

    pub fn on_gravity_activity(&mut self) {
        if self.store.profile.isolated || self.gravity_flow.busy() || self.gravity_auto.counting() {
            return;
        }
        let auto_refresh = self.store.setting("autoRefreshQuota") != false;
        let auto_switch = self.store.setting("autoSwitchOnLimit") == true;
        if !auto_refresh && !auto_switch {
            return;
        }
        let now = ms();
        let (_, debounce_ms) =
            auto::activity_cadence(self.gravity_auto.cached_usage.as_ref(), auto_switch, now);
        self.gravity_auto
            .note_activity(now, debounce_ms, self.gravity_usage_job.is_some());
    }

    // Only an explicit user action may unlock the local store again. A
    // scheduled probe without an unlocked vault keeps the cached quota.
    fn gravity_probe_cipher(&mut self, interactive: bool) -> Result<Vault> {
        if interactive || cfg!(windows) {
            return self.gravity_vault(true);
        }
        self.store
            .profile
            .vault
            .clone()
            .ok_or_else(|| "请先手动刷新 Antigravity 额度。".into())
    }

    fn spawn_gravity_usage_refresh(&mut self, cli_info: cli::CliInfo, id: String) {
        if !cli_info.installed || !cli_info.supports_usage {
            return;
        }
        self.gravity_auto.clear_activity();
        if self.gravity_usage_job.is_some() {
            self.gravity_auto.pending_refresh = Some(id);
            return;
        }
        if self.gravity_auto.active_id() != Some(&id) {
            return;
        }
        if self.start_gravity_probe(cli_info, Some(id), None).is_err() {
            self.gravity_auto.record_failure(ms());
        }
    }

    fn spawn_gravity_backup_usage_refresh(
        &mut self,
        cli_info: cli::CliInfo,
        account: &vault::VaultAccount,
    ) {
        if !cli_info.installed || !cli_info.supports_usage || self.gravity_usage_job.is_some() {
            return;
        }
        if self
            .start_gravity_probe(cli_info, Some(account.id.clone()), None)
            .is_err()
        {
            self.gravity_auto.defer_backup_failure(&account.id, ms());
        }
    }

    fn start_gravity_probe(
        &mut self,
        cli_info: cli::CliInfo,
        requested: Option<String>,
        reply: Option<Answer>,
    ) -> Result<()> {
        let prepare = || -> Result<_> {
            let root = self.gravity_root()?;
            let active_id = self.gravity_auto.active_id().map(str::to_owned);
            let id = requested.or_else(|| active_id.clone());
            let credential = if let Some(id) = &id {
                let vault = vault::load(&root)?;
                let row = vault
                    .accounts
                    .iter()
                    .find(|a| a.id == *id)
                    .ok_or("找不到该账号。")?;
                let cipher = self.gravity_probe_cipher(reply.is_some())?;
                vault::decrypt_credentials(row, &cipher)?
            } else if reply.is_some()
                && self
                    .gravity_auto
                    .current
                    .as_ref()
                    .is_some_and(|c| c["signedIn"] == true)
            {
                // A user can explicitly check an unsaved desktop login once.
                // It still runs isolated and is never persisted automatically.
                #[cfg(target_os = "macos")]
                let _quiet = quiet_keychain()?;
                let native = cred::read_native_credential(&self.gravity_home()?)?
                    .ok_or("未检测到当前 Antigravity 登录，请先点击「添加账号」完成登录。")?;
                let current = self
                    .gravity_auto
                    .current
                    .as_ref()
                    .ok_or(cred::CREDENTIAL_CONFLICT)?;
                let matches = match current["subject"].as_str() {
                    Some(subject) => native.subject() == Some(subject),
                    None => native
                        .best_email()
                        .is_some_and(|e| e.eq_ignore_ascii_case(text(&current["email"]))),
                };
                if !matches {
                    return Err(cred::CREDENTIAL_CONFLICT.into());
                }
                native
            } else {
                return Err("找不到该账号。".into());
            };
            Ok((self.gravity_scratch()?, id == active_id, id, credential))
        };
        let (root, active, id, credential) = match prepare() {
            Ok(data) => data,
            Err(e) => {
                if let Some(reply) = reply {
                    answer(Some(reply), Err(e));
                    return Ok(());
                }
                return Err(e);
            }
        };
        if active {
            self.gravity_auto.clear_activity();
        }
        let tx = self.tx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let fingerprint = credential.content_hash;
        let worker = thread::spawn(move || {
            let result =
                cli::fetch_usage_for_credential(&cli_info, &root, &credential.contents, &flag);
            let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                GravityEvent::UsageReady,
            )));
            result
        });
        self.gravity_usage_job = Some(UsageJob {
            cancel,
            worker,
            account_id: id,
            fingerprint,
            active,
            reply,
        });
        Ok(())
    }

    pub fn gravity_usage_async(&mut self, args: &V, reply: Option<Answer>) {
        if self.gravity_flow.busy() || self.gravity_usage_job.is_some() {
            answer(reply, Err("登录或额度刷新中，请稍后再试。".into()));
            return;
        }
        let cli_info = self.ensure_cli(false);
        if !cli_info.installed {
            answer(
                reply,
                Err("尚未安装官方 Antigravity CLI (agy)，请先安装。".into()),
            );
            return;
        }
        if !cli_info.supports_usage {
            answer(
                reply,
                Err("当前 Antigravity CLI 版本过旧，请更新到 1.1.11 及以上。".into()),
            );
            return;
        }
        let id = args[0]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let _ = self.start_gravity_probe(cli_info, id, reply);
    }

    // Convert the two Gemini windows to the same percent/seconds contract
    // used by the Codex tray. Never substitute a 3rd-party model's bucket.
    fn gravity_tray_quota(usage: &vault::UsageSnapshot) -> V {
        let (five, week) = auto::gemini_buckets(usage);
        let window = |b: &vault::UsageBucket| {
            json!({
                "usedPercent": 100. - b.remaining_percent,
                "resetsAt": b.resets_at.map(|ms| ms as f64 / 1000.),
            })
        };
        json!({"session":five.map(window),"weekly":week.map(window)})
    }

    pub fn gravity_menu(&self) -> Result<V> {
        let root = self.gravity_root()?;
        let mut items = Vec::new();
        let vault = vault::load(&root)?;
        let active_id = self.gravity_auto.active_id();
        let active = vault
            .accounts
            .iter()
            .find(|a| Some(a.id.as_str()) == active_id);
        let login = self.gravity_auto.current.as_ref();
        let name = active.map(|row| row.display_name.as_str()).or_else(|| {
            login
                .filter(|current| current["signedIn"] == true)
                .and_then(|current| current["email"].as_str())
        });
        let issue = active.and_then(|a| a.usage_error.as_deref()).or_else(|| {
            if login.is_some_and(|c| c["error"].is_string()) {
                Some("access")
            } else if active.is_none() && name.is_some() {
                Some("unsaved")
            } else {
                None
            }
        });

        for account in &vault.accounts {
            items.push(json!({
                "kind": "switch",
                "id": account.id,
                "name": account.display_name,
                "isActive": active_id == Some(account.id.as_str()),
            }));
        }

        if items.is_empty() && Self::resolve_gravity_exe().is_some() {
            items.push(json!({
                "kind": "open",
                "id": "primary",
                "name": self.tr("主账号", "Primary"),
                "isActive": false,
            }));
        }
        Ok(json!({
            "rows": items,
            "name": name,
            "quota": active.and_then(|a| a.usage.as_ref()).map(Self::gravity_tray_quota),
            "issue": issue,
        }))
    }

    fn observe_gravity_login(
        &mut self,
        root: &Path,
        vault: &mut vault::AccountVault,
        interactive: bool,
    ) -> Result<()> {
        let home = self.gravity_home()?;
        #[cfg(target_os = "macos")]
        let _quiet = if interactive { None } else { quiet_keychain()? };
        self.apply_gravity_login(
            root,
            vault,
            interactive,
            cred::read_native_credential(&home),
        )
    }

    fn apply_gravity_login(
        &mut self,
        root: &Path,
        vault: &mut vault::AccountVault,
        interactive: bool,
        observed: Result<Option<cred::NativeCredential>>,
    ) -> Result<()> {
        let current = match observed {
            Ok(c) => c,
            Err(e) => {
                // A locked keychain is not a logout. The last confirmed identity
                // can still use the local vault, but cannot authorize a switch.
                if let Some(known) = &mut self.gravity_auto.current {
                    if interactive || known["signedIn"] != true {
                        known["error"] = json!(e.message);
                    }
                } else {
                    self.remember_gravity_login(vault, None, Some(e.message));
                }
                return Ok(());
            }
        };
        let old_id = self.gravity_auto.active_id().map(str::to_owned);
        let mut dirty = false;
        let mut error = None;
        if !vault.accounts.is_empty() {
            match self.gravity_probe_cipher(interactive) {
                Ok(cipher) => {
                    if let Some(c) = &current {
                        if let Some(i) = vault::find_matching(vault, c) {
                            dirty = vault::sync_credential(&mut vault.accounts[i], &cipher, c);
                        }
                    }
                }
                Err(e) => error = Some(e.message),
            }
        }
        if vault.pending_selection.is_some() {
            vault::reconcile(vault, current.as_ref());
            dirty = true;
        }
        if dirty {
            vault::save(root, vault)?;
        }
        self.remember_gravity_login(vault, current.as_ref(), error);
        if old_id.as_deref() != self.gravity_auto.active_id() {
            self.gravity_auto.verifying = None;
            self.gravity_auto.pending_refresh = None;
            self.gravity_auto.reset_backoff();
            if old_id.is_some() || !interactive {
                self.gravity_auto.next_refresh = ms();
            }
        }
        Ok(())
    }

    pub(crate) fn poll_gravity_identity(&mut self) -> Result<()> {
        let root = self.gravity_root()?;
        let mut vault = vault::load(&root)?;
        if vault.accounts.is_empty() {
            return Ok(());
        }
        let before = self.gravity_auto.current.clone();
        self.observe_gravity_login(&root, &mut vault, false)?;
        if self.gravity_auto.current != before {
            self.emit_gravity_changed();
        }
        Ok(())
    }

    fn remember_gravity_login(
        &mut self,
        vault: &vault::AccountVault,
        current: Option<&cred::NativeCredential>,
        error: Option<String>,
    ) {
        self.gravity_auto.next_identity_check = ms() + 60_000;
        let active = current
            .and_then(|c| vault::find_matching(vault, c))
            .map(|i| &vault.accounts[i]);
        self.gravity_auto.cached_usage = active.and_then(|a| a.usage.clone());
        let active_account_id = active.map(|a| &a.id);
        let desktop_label = label(&self.store.profile.app_data.join("Antigravity"));
        self.gravity_auto.current = Some(match (current, error) {
            (Some(c), error) => json!({
                "signedIn": true,
                "email": c.best_email().map(str::to_owned).or(desktop_label),
                "subject": c.subject(),
                "tier": c.tier,
                "authMethod": c.auth_method,
                "hasRefreshToken": c.refresh_token.is_some(),
                "expiresAt": c.expires_at,
                "matchedAccountId": active_account_id,
                "error": error,
            }),
            (None, err) => json!({
                "signedIn": false,
                "email": V::Null,
                "subject": V::Null,
                "tier": V::Null,
                "authMethod": "",
                "matchedAccountId": V::Null,
                "error": err,
            }),
        });
    }

    fn build_gravity_auth_state(&mut self, force_cli: bool, check_login: bool) -> Result<V> {
        let root = self.gravity_root()?;
        if force_cli {
            self.gravity_auto.reset_backoff();
        }
        let cli_info = self.ensure_cli(force_cli);
        let exe = Self::resolve_gravity_exe();
        // A corrupt legacy Space list prevents safe process control but
        // must not hide accounts or disable isolated quota checks.
        let main_running = exe
            .as_ref()
            .map(|p| is_primary_running(&root, p))
            .transpose();

        let mut vault = vault::load(&root)?;
        if check_login {
            // A panel may detect an external account change before the next
            // background poll. Do not leave the previous identity in the tray.
            let before = self.gravity_auto.current.clone();
            self.observe_gravity_login(&root, &mut vault, before.is_none())?;
            if self.gravity_auto.current != before {
                self.emit_gravity_changed();
            }
        }
        let current_json = &self.gravity_auto.current;
        let active_account_id = self.gravity_auto.active_id();
        let accounts: Vec<V> = vault
            .accounts
            .iter()
            .map(|a| {
                let mut view = vault::account_view(a, active_account_id);
                view["planState"] = json!(self.gravity_plans.state(a, &cli_info));
                view
            })
            .collect();

        Ok(json!({
            "cli": cli_info,
            "desktop": {
                "installed": exe.is_some(),
                "statusUnknown": main_running.is_err(),
                "running": main_running.ok().flatten().unwrap_or(false),
            },
            "current": current_json,
            "accounts": accounts,
            "activeAccountId": active_account_id,
            "selectedAccountId": vault.selected_account_id,
            "login": self.gravity_flow.view(),
            "usageBusy": self.gravity_usage_job.is_some(),
            "restartAfterSwitch": self.store.setting("restartAfterSwitch") != false,
        }))
    }

    pub fn gravity_auth(&mut self, op: &str, args: &V) -> Result<V> {
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        match op {
            "gravity:auth-state" => self.build_gravity_auth_state(args[0] == true, args[1] == true),
            "gravity:auth-retry" => {
                if self.gravity_flow.busy() || self.gravity_usage_job.is_some() {
                    return Err("登录或额度刷新中，请稍后再试。".into());
                }
                let mut vault = vault::load(&root)?;
                self.observe_gravity_login(&root, &mut vault, true)?;
                self.gravity_auto.reset_backoff();
                self.gravity_auto.next_refresh = ms();
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false, false)
            }
            "gravity:auth-save-current" => {
                if self.gravity_flow.busy() {
                    return Err("请先完成或取消当前的登录流程。".into());
                }
                let mut current = cred::read_native_credential(&home)?
                    .ok_or("未检测到当前 Antigravity 登录，请先点击「添加账号」完成登录。")?;
                if current.subject().is_none() || current.best_email().is_none() {
                    if let Ok(identity) = cred::fetch_google_identity(&current.access_token) {
                        current.identity = Some(identity);
                    }
                }
                let label_arg = (!args[0].is_null()).then(|| text(&args[0]));
                let mut vault = vault::load(&root)?;
                let cipher = self.gravity_vault(!vault.accounts.is_empty())?;
                let (saved_id, _) = vault::upsert_account(
                    &mut vault, &cipher, &current, label_arg, None, None, true,
                )?;
                vault::save(&root, &vault)?;
                self.gravity_auto.reset_backoff();
                let cli_info = self.ensure_cli(false);
                self.remember_gravity_login(&vault, Some(&current), None);
                self.spawn_gravity_usage_refresh(cli_info, saved_id);
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false, false)
            }
            "gravity:auth-login-start" => {
                let _ = self.cancel_gravity_countdown(false);
                let cli_info = self.ensure_cli(true);
                if !cli_info.installed {
                    return Err("尚未安装官方 Antigravity CLI (agy)，请先前往官方页面安装。".into());
                }
                let label_arg = (!args[0].is_null())
                    .then(|| text(&args[0]).trim().to_owned())
                    .filter(|s| !s.is_empty());
                if let Some(ref name) = label_arg {
                    vault::validate_label(name)?;
                }
                let target_id = (!args[1].is_null())
                    .then(|| text(&args[1]).trim().to_owned())
                    .filter(|s| !s.is_empty());

                if self.gravity_usage_job.is_some() {
                    return Err("额度刷新中，请稍后再试。".into());
                }
                let previous = cred::read_native_raw(&home)?.map(|(raw, _)| raw);
                if let Some(raw) = &previous {
                    cred::parse_native_credential(raw)?;
                }
                let view = self.gravity_flow.start(
                    cli_info,
                    self.gravity_scratch()?,
                    label_arg,
                    target_id,
                    previous,
                    self.tx.clone(),
                )?;
                self.emit_gravity_changed();
                Ok(view)
            }
            "gravity:auth-login-submit" => {
                let view = self.gravity_flow.submit(text(&args[0]))?;
                self.emit_gravity_changed();
                Ok(view)
            }
            "gravity:auth-login-cancel" => {
                let view = self.gravity_flow.cancel("cancelled", "已取消登录。");
                self.emit_gravity_changed();
                Ok(view)
            }
            "gravity:auth-login-open" => {
                let url = self
                    .gravity_flow
                    .url
                    .as_deref()
                    .and_then(cli::agy_login_link)
                    .ok_or("当前没有可打开的登录链接。")?;
                self.dialog("open", json!([url]))?;
                Ok(self.gravity_flow.view())
            }
            "gravity:auth-switch" => {
                let _ = self.cancel_gravity_countdown(false);
                let id = text(&args[0]);
                let restart = args[1]
                    .as_bool()
                    .unwrap_or_else(|| self.store.setting("restartAfterSwitch") != false);
                self.switch_gravity_account(id, restart)
            }
            "gravity:auth-rename" => {
                let mut vault = vault::load(&root)?;
                vault::rename_account(&mut vault, text(&args[0]), text(&args[1]))?;
                vault::save(&root, &vault)?;
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false, false)
            }
            "gravity:auth-delete" => {
                let _ = self.cancel_gravity_countdown(false);
                let mut vault = vault::load(&root)?;
                vault::delete_account(&mut vault, text(&args[0]))?;
                vault::save(&root, &vault)?;
                if self.gravity_auto.active_id() == Some(text(&args[0])) {
                    if let Some(current) = &mut self.gravity_auto.current {
                        current["matchedAccountId"] = V::Null;
                    }
                    self.gravity_auto.cached_usage = None;
                }
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false, false)
            }
            "gravity:restart" => {
                let _ = self.cancel_gravity_countdown(false);
                let exe = Self::resolve_gravity_exe().ok_or("未找到 Antigravity 桌面版。")?;
                stop_primary(&root, &exe)?;
                launch_primary(&exe)?;
                self.emit_gravity_changed();
                Ok(json!({"ok": true}))
            }
            _ => Err("操作无效。".into()),
        }
    }

    fn switch_gravity_account(&mut self, id: &str, restart: bool) -> Result<V> {
        if self.gravity_flow.busy() {
            return Err("请先完成或取消当前的登录流程。".into());
        }
        if self.gravity_usage_job.is_some() {
            return Err("额度刷新中，请稍后再试。".into());
        }
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        let mut vault = vault::load(&root)?;
        let target_idx = vault
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or("找不到该账号。")?;
        let cipher = self.gravity_vault(true)?;
        let target_cred = vault::decrypt_credentials(&vault.accounts[target_idx], &cipher)?;

        let prev_raw = cred::read_native_raw(&home)?.map(|(raw, _)| raw);
        let prev_cred = prev_raw
            .as_ref()
            .map(|s| cred::parse_native_credential(s))
            .transpose()?;
        if let Some(prev) = &prev_cred {
            if vault::find_matching(&vault, prev) == Some(target_idx) {
                self.remember_gravity_login(&vault, Some(prev), None);
                return self.build_gravity_auth_state(false, false);
            }
            if let Some(i) = vault::find_matching(&vault, prev) {
                if vault::sync_credential(&mut vault.accounts[i], &cipher, prev) {
                    vault::save(&root, &vault)?;
                }
            }
        }
        let exe = Self::resolve_gravity_exe();
        if restart {
            if let Some(ref exe_path) = exe {
                stop_primary(&root, exe_path)?;
            }
        }

        // Re-read after stopping desktop so a same-account token refresh during shutdown
        // is preserved instead of causing a spurious conflict, while external account
        // changes still abort safely.
        let live_raw = cred::read_native_raw(&home)?.map(|(raw, _)| raw);
        let expected_raw = if live_raw.as_deref() == prev_raw.as_deref() {
            prev_raw
        } else {
            let live_cred = live_raw
                .as_deref()
                .and_then(|raw| cred::parse_native_credential(raw).ok());
            match (&prev_cred, &live_cred) {
                (Some(before), Some(after)) if cred::same_account(before, after) => {
                    if let Some(i) = vault::find_matching(&vault, after) {
                        vault::sync_credential(&mut vault.accounts[i], &cipher, after);
                    }
                    live_raw
                }
                _ => return Err(cred::CREDENTIAL_CONFLICT.into()),
            }
        };

        vault::activate(
            &root,
            &home,
            &mut vault,
            id,
            &target_cred,
            expected_raw.as_deref().map(String::as_str),
        )?;
        self.remember_gravity_login(&vault, Some(&target_cred), None);
        self.gravity_auto.reset_backoff();
        self.gravity_auto.clear_activity();

        if restart {
            if let Some(ref exe_path) = exe {
                launch_primary(exe_path)?;
            }
        }

        let cli_info = self.ensure_cli(false);
        self.spawn_gravity_usage_refresh(cli_info, id.to_owned());
        self.emit_gravity_changed();
        self.build_gravity_auth_state(false, false)
    }

    pub fn gravity_tick(&mut self, elapsed: i64) {
        if self.store.profile.isolated {
            return;
        }
        self.tick_plans();
        if self.gravity_auto.warning.is_some() {
            self.tick_gravity_countdown();
            return;
        }
        let t = ms();
        if (!self.gravity_auto.watch_root_started || !self.gravity_auto.watch_conv_started)
            && t >= self.gravity_auto.next_watch_probe
        {
            self.start_gravity_watchers();
        }
        if elapsed > 60_000 {
            self.gravity_auto.next_refresh = t + 30_000 + auto::jitter(60_000);
            self.gravity_auto.next_backup_scan = t + 60_000;
            self.gravity_auto.reset_backoff();
        }
        if self.gravity_flow.busy() || self.gravity_usage_job.is_some() {
            return;
        }
        let auto_refresh = self.store.setting("autoRefreshQuota") != false;
        let auto_switch = self.store.setting("autoSwitchOnLimit") == true;
        if !auto_refresh && !auto_switch {
            self.gravity_auto.clear_activity();
            return;
        }
        // Login observation is independent of quota probes. Never retry
        // interactive access when a user denies a startup prompt.
        if self.gravity_auto.current.is_some()
            && (t >= self.gravity_auto.next_identity_check || elapsed > 60_000)
        {
            self.gravity_auto.next_identity_check = t + 60_000;
            let _ = self.poll_gravity_identity();
        }
        // Backoff belongs to the active login. Other accounts keep their
        // own independent staggered schedule.
        let periodic_due = auto_refresh
            && t >= self.gravity_auto.backoff_until
            && t >= self.gravity_auto.next_refresh;
        let (cooldown_ms, _) =
            auto::activity_cadence(self.gravity_auto.cached_usage.as_ref(), auto_switch, t);
        let activity_due = self.gravity_auto.activity_ready(t, cooldown_ms);
        if !periodic_due && !activity_due {
            if auto_refresh && t >= self.gravity_auto.next_backup_scan {
                self.gravity_auto.next_backup_scan = t + auto::BACKUP_SCAN_INTERVAL_MS;
                let Ok(root) = self.gravity_root() else {
                    return;
                };
                let cli_info = self.ensure_cli(false);
                if !cli_info.installed || !cli_info.supports_usage {
                    return;
                }
                let Ok(vault) = vault::load(&root) else {
                    return;
                };
                if vault.accounts.is_empty() {
                    return;
                }
                let active_id = self.gravity_auto.active_id().map(str::to_owned);
                if let Some(backup_id) = self.gravity_auto.next_due_backup(
                    &vault.accounts,
                    active_id.as_deref(),
                    t,
                    auto::jitter,
                ) {
                    if let Some(account) = vault.accounts.iter().find(|a| a.id == backup_id) {
                        self.gravity_auto
                            .schedule_backup(account, t, false, auto::jitter);
                        self.spawn_gravity_backup_usage_refresh(cli_info, account);
                    }
                }
            }
            return;
        }
        self.gravity_auto.clear_activity();
        let Ok(root) = self.gravity_root() else {
            self.gravity_auto.next_refresh = t + 1_800_000;
            self.gravity_auto.backoff_until = t + 1_800_000;
            return;
        };
        let cli_info = self.ensure_cli(false);
        if !cli_info.installed || !cli_info.supports_usage {
            self.gravity_auto.next_refresh = t + 1_800_000;
            self.gravity_auto.backoff_until = t + 1_800_000;
            return;
        }
        let vault = vault::load(&root).unwrap_or_default();
        if vault.accounts.is_empty() {
            self.gravity_auto.cached_usage = None;
            self.gravity_auto.next_refresh = t + 1_800_000;
            return;
        }
        let Some(account) = vault
            .accounts
            .iter()
            .find(|a| self.gravity_auto.active_id() == Some(&a.id))
        else {
            self.gravity_auto.cached_usage = None;
            self.gravity_auto.next_refresh = t + 900_000;
            return;
        };
        let cached_usage = account.usage.as_ref();
        self.gravity_auto.cached_usage = cached_usage.cloned();
        self.gravity_auto.next_refresh = auto::next_refresh_at(cached_usage, t, auto::jitter);
        if account.usage_error.as_deref() != Some("reauth") {
            self.spawn_gravity_usage_refresh(cli_info, account.id.clone());
        }
    }

    fn maybe_warn_gravity_switch(
        &mut self,
        usage: &vault::UsageSnapshot,
        mut round: auto::Verification,
    ) {
        let expected_id = round.source.as_str();
        if round.expired()
            || self.store.profile.isolated
            || self.store.setting("autoSwitchOnLimit") != true
            || self.recovery.counting()
            || self.gravity_auto.counting()
            || self.gravity_flow.busy()
            || self.login.busy()
        {
            return;
        }
        let now = ms();
        let Some(depletion_key) = auto::active_depletion_key(expected_id, usage, now) else {
            return;
        };
        if self.gravity_auto.active_id() != Some(expected_id)
            || self.gravity_auto.is_dismissed(&depletion_key)
        {
            return;
        }
        let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) else {
            return;
        };
        #[cfg(target_os = "macos")]
        let Ok(_quiet) = quiet_keychain() else {
            return;
        };
        let Ok(Some(current)) = cred::read_native_credential(&home) else {
            return;
        };
        let Ok(vault) = vault::load(&root) else {
            return;
        };
        let Some(source_idx) = vault::find_matching(&vault, &current) else {
            return;
        };
        let source = &vault.accounts[source_idx];
        if source.id != expected_id {
            return;
        }
        // Probe at most three different candidates per depletion check. A
        // stale or failed first choice must not block a healthy alternate.
        let target = loop {
            let Some(target) = auto::select_candidate(&vault.accounts, &round, now) else {
                return;
            };
            if auto::verified_candidate(target, now, 60_000) {
                break target;
            }
            if round.tried.len() >= 3 || self.gravity_usage_job.is_some() || round.expired() {
                return;
            }
            round.tried.insert(target.id.clone());
            let cli = self.ensure_cli(false);
            self.spawn_gravity_backup_usage_refresh(cli, target);
            if self.gravity_usage_job.is_some() {
                self.gravity_auto.verifying = Some(round);
                return;
            }
        };
        let seconds = self
            .store
            .setting("autoSwitchCountdownSeconds")
            .as_u64()
            .filter(|n| (1..=300).contains(n))
            // Zero disables the Codex countdown only.
            .unwrap_or(5);
        let restart = self.store.setting("restartAfterSwitch") != false;
        let details = json!({
            "provider": "antigravity",
            "targetLabel": target.display_name,
            "taskCount": 0,
            "usesReset": false,
            "authRevoked": false,
            "restart": restart,
            "seconds": seconds,
        });
        if self.ui("countdown", json!([])).is_ok() {
            self.gravity_auto.warning = Some(auto::GravityWarning {
                source_id: source.id.clone(),
                source_digest: current.digest,
                target_id: target.id.clone(),
                depletion_key,
                details,
                deadline: None,
                last: now,
            });
        }
    }

    pub fn ready_gravity_countdown(&mut self) -> Result<V> {
        let Some(w) = &mut self.gravity_auto.warning else {
            return Ok(V::Null);
        };
        let show = w.deadline.is_none();
        if show {
            w.deadline = Some(
                Instant::now() + Duration::from_secs(w.details["seconds"].as_u64().unwrap_or(5)),
            );
            w.last = ms();
        }
        let details = w.details.clone();
        if show {
            self.ui("show", json!([]))?;
        }
        Ok(details)
    }

    pub fn cancel_gravity_countdown(&mut self, remember_dismiss: bool) -> Result<V> {
        let Some(w) = self.gravity_auto.warning.take() else {
            return Ok(json!(false));
        };
        let _ = self.ui("destroy", json!([]));
        if remember_dismiss {
            self.gravity_auto.dismiss(w.depletion_key);
        }
        Ok(json!(true))
    }

    fn tick_gravity_countdown(&mut self) {
        let Some(w) = self.gravity_auto.warning.as_mut() else {
            return;
        };
        let gap = ms() - w.last;
        let Some(deadline) = w.deadline else {
            if gap > 10_000 {
                let _ = self.cancel_gravity_countdown(false);
            }
            return;
        };
        if !(0..=5_000).contains(&gap) {
            let _ = self.cancel_gravity_countdown(false);
            return;
        }
        w.last = ms();
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64()
            .ceil() as u64;
        w.details["seconds"] = json!(left);
        let details = w.details.clone();
        if self.ui("visible", json!(["countdown"])).ok() != Some(json!(true)) {
            let _ = self.cancel_gravity_countdown(true);
            return;
        }
        if left > 0 {
            let _ = self.ui(
                "emit",
                json!(["countdown", "recovery-countdown:changed", details]),
            );
            return;
        }
        let Some(w) = self.gravity_auto.warning.take() else {
            return;
        };
        let _ = self.ui("destroy", json!([]));
        if self.store.setting("autoSwitchOnLimit") != true || self.gravity_flow.busy() {
            return;
        }
        #[cfg(target_os = "macos")]
        let Ok(_quiet) = quiet_keychain() else {
            return;
        };
        let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) else {
            return;
        };
        let Ok(Some(current)) = cred::read_native_credential(&home) else {
            return;
        };
        let Ok(vault) = vault::load(&root) else {
            return;
        };
        let still_source = current.digest == w.source_digest
            || vault::find_matching(&vault, &current)
                .is_some_and(|idx| vault.accounts[idx].id == w.source_id);
        if !still_source
            || self.gravity_usage_job.is_some()
            || self.login.busy()
            || !vault
                .accounts
                .iter()
                .any(|a| a.id == w.target_id && auto::verified_candidate(a, ms(), 365_000))
            || !vault
                .accounts
                .iter()
                .find(|a| a.id == w.source_id)
                .and_then(|a| a.usage.as_ref())
                .is_some_and(|u| auto::active_depletion_key(&w.source_id, u, ms()).is_some())
        {
            return;
        }
        let restart = self.store.setting("restartAfterSwitch") != false;
        match self.switch_gravity_account(&w.target_id, restart) {
            Ok(_) => self.gravity_auto.dismiss(w.depletion_key),
            Err(err) => eprintln!("Antigravity auto-switch failed: {}", err.message),
        }
    }

    fn flush_pending_gravity_refresh(&mut self) {
        if self.gravity_usage_job.is_some() || self.gravity_flow.busy() {
            return;
        }
        let Some(account_id) = self.gravity_auto.pending_refresh.take() else {
            return;
        };
        let cli_info = self.ensure_cli(false);
        self.spawn_gravity_usage_refresh(cli_info, account_id);
    }

    fn commit_gravity_login(
        &mut self,
        done: auth_flow::CompletedLogin,
    ) -> Result<(Option<String>, bool)> {
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        let mut vault = vault::load(&root)?;
        let cipher = self.gravity_vault(!vault.accounts.is_empty())?;
        let previous = done.previous.as_deref().map(String::as_str);
        let live = cred::read_native_raw(&home)?.map(|(s, _)| s);
        let previous_login = previous.map(cred::parse_native_credential).transpose()?;
        let current = live
            .as_deref()
            .map(|raw| cred::parse_native_credential(raw))
            .transpose()?;
        // Adding a backup must never replace a live desktop session. A
        // refreshed access token for the same user is not an account switch.
        let kept = previous_login
            .as_ref()
            .is_some_and(|c| !cred::same_account(c, &done.credential));
        if !kept
            && live.as_deref().map(String::as_str) != previous
            && !matches!((&previous_login, &current), (Some(before),Some(after)) if cred::same_account(before, after))
        {
            return Err(cred::CREDENTIAL_CONFLICT.into());
        }
        let (id, _) = vault::upsert_account(
            &mut vault,
            &cipher,
            &done.credential,
            self.gravity_flow.label.as_deref(),
            self.gravity_flow.target_id.as_deref(),
            done.usage,
            false,
        )?;
        let cli = self.ensure_cli(false);
        if kept {
            vault::save(&root, &vault)?;
            let i = vault
                .accounts
                .iter()
                .position(|a| a.id == id)
                .ok_or("找不到该账号。")?;
            self.remember_gravity_login(&vault, current.as_ref(), None);
            self.spawn_gravity_backup_usage_refresh(cli, &vault.accounts[i]);
        } else {
            vault::activate(
                &root,
                &home,
                &mut vault,
                &id,
                &done.credential,
                live.as_deref().map(String::as_str),
            )?;
            self.remember_gravity_login(&vault, Some(&done.credential), None);
            self.spawn_gravity_usage_refresh(cli, id);
        }
        self.gravity_auto.reset_backoff();
        Ok((done.credential.best_email().map(str::to_owned), kept))
    }

    fn record_gravity_usage(
        &mut self,
        id: Option<&str>,
        fingerprint: &str,
        active: bool,
        result: &cli::IsolatedUsageResult,
    ) -> Result<()> {
        let root = self.gravity_root()?;
        let mut vault = vault::load(&root)?;
        let active_id = self.gravity_auto.active_id();
        let now = ms();
        let role_changed = active != (id == active_id);
        let Some(id) = id else {
            if role_changed {
                return Err(cred::CREDENTIAL_CONFLICT.into());
            }
            // Unsaved manual requests have no local row to compare against.
            #[cfg(target_os = "macos")]
            let _quiet = quiet_keychain()?;
            if !cred::read_native_credential(&self.gravity_home()?)?
                .is_some_and(|c| c.content_hash == fingerprint)
            {
                return Err(cred::CREDENTIAL_CONFLICT.into());
            }
            return Ok(());
        };
        let i = vault
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or(cred::CREDENTIAL_CONFLICT)?;
        let cipher = self.gravity_probe_cipher(false)?;
        let row = &mut vault.accounts[i];
        if vault::decrypt_credentials(row, &cipher)?.content_hash != fingerprint {
            return Err(cred::CREDENTIAL_CONFLICT.into());
        }
        sync_updated_vault_credential(row, &cipher, fingerprint, result.updated_raw.as_ref())?;
        if role_changed {
            // The isolated profile still belongs to this exact credential.
            // Preserve its rotation without attributing quota to a new login.
            if result.updated_raw.is_some() {
                vault::save(&root, &vault)?;
            }
            return Err(cred::CREDENTIAL_CONFLICT.into());
        }
        let usage = match &result.usage {
            Ok(usage) => usage,
            Err(error) => {
                // Persist only a coarse failure state, never raw CLI output.
                row.usage_error = Some(
                    if error.code == "AGY_AUTH" {
                        "reauth"
                    } else {
                        "stale"
                    }
                    .into(),
                );
                vault::save(&root, &vault)?;
                return Ok(());
            }
        };
        row.usage_error = None;
        row.usage = Some(usage.clone());
        vault::save(&root, &vault)?;
        self.gravity_plans.queue(&vault.accounts[i], now);
        self.gravity_auto
            .reconcile_recovery(&vault.accounts[i].id, usage, now);
        if !active {
            self.gravity_auto
                .schedule_backup(&vault.accounts[i], now, false, auto::jitter);
        }
        if active {
            self.gravity_auto.record_success(now);
            self.gravity_auto.cached_usage = Some(usage.clone());
            self.gravity_auto.next_refresh = auto::next_refresh_at(Some(usage), now, auto::jitter);
            self.maybe_warn_gravity_switch(usage, auto::Verification::new(id));
        }
        Ok(())
    }

    pub fn on_gravity_event(&mut self, event: GravityEvent) {
        match event {
            GravityEvent::LoginUrl { flow_id, url } => {
                if self.gravity_flow.on_url(flow_id, url) {
                    self.emit_gravity_changed();
                }
            }
            GravityEvent::LoginCompleted { flow_id, result } => {
                if self.gravity_flow.flow_id != flow_id || !self.gravity_flow.busy() {
                    return;
                }
                let outcome =
                    result.and_then(|done| self.commit_gravity_login(*done).map_err(|e| e.message));
                match outcome {
                    Ok((email, kept)) => {
                        self.gravity_flow.finish(flow_id, email, kept);
                    }
                    Err(msg) => {
                        self.gravity_flow.fail(flow_id, msg);
                    }
                }
                self.emit_gravity_changed();
                self.flush_pending_gravity_refresh();
            }
            GravityEvent::UsageReady => {
                let Some(job) = self.gravity_usage_job.take() else {
                    return;
                };
                let result = job
                    .worker
                    .join()
                    .unwrap_or_else(|_| Err("额度查询失败。".into()));
                self.finish_gravity_usage(
                    job.account_id,
                    job.fingerprint,
                    job.active,
                    result,
                    job.reply,
                );
            }
        }
    }

    fn finish_gravity_usage(
        &mut self,
        id: Option<String>,
        fingerprint: String,
        active: bool,
        result: Result<cli::IsolatedUsageResult>,
        reply: Option<Answer>,
    ) {
        let outcome = result.and_then(|res| {
            // Only a successful explicit refresh can bypass failure backoff.
            // Completed plan lookups retain their normal daily cache.
            if reply.is_some() && res.usage.is_ok() {
                if let Some(id) = id.as_deref() {
                    self.gravity_plans.allow_manual_retry(id);
                }
            }
            self.record_gravity_usage(id.as_deref(), &fingerprint, active, &res)?;
            Ok(json!({"usage":res.usage?,"accountId":id}))
        });
        if outcome.is_err() {
            if active && id.as_deref() == self.gravity_auto.active_id() {
                self.gravity_auto.record_failure(ms())
            } else if !active {
                if let Some(id) = &id {
                    self.gravity_auto.defer_backup_failure(id, ms());
                }
            }
        }
        if !active {
            if let (Some(round), Some(id)) = (self.gravity_auto.verifying.take(), id.as_deref()) {
                self.continue_gravity_verification(round, id, outcome.is_ok());
            }
        }
        self.emit_gravity_changed();
        answer(reply, outcome);
        self.flush_pending_gravity_refresh();
    }

    fn continue_gravity_verification(
        &mut self,
        mut round: auto::Verification,
        id: &str,
        success: bool,
    ) {
        if self.gravity_auto.active_id() != Some(&round.source) || round.expired() {
            return;
        }
        let Ok(vault) = self.gravity_root().and_then(|root| vault::load(&root)) else {
            return;
        };
        // Only a verified candidate may re-enter the ranking in this round.
        if success
            && vault
                .accounts
                .iter()
                .any(|row| row.id == id && auto::verified_candidate(row, ms(), 60_000))
        {
            round.tried.remove(id);
        }
        if let Some(usage) = vault
            .accounts
            .iter()
            .find(|row| row.id == round.source)
            .and_then(|row| row.usage.as_ref())
        {
            self.maybe_warn_gravity_switch(usage, round);
        }
    }

    pub fn open_gravity_primary(&self, id: &str) -> Result<V> {
        if id != "primary" {
            return Err("仅支持默认窗口。".into());
        }
        self.gravity_root()?;
        let exe = Self::resolve_gravity_exe().ok_or("未找到 Antigravity 桌面版。")?;
        launch_primary(&exe)?;
        Ok(V::Null)
    }
}
