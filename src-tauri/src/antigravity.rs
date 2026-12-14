//! Windows Antigravity manager:
//! - Orca-inspired shared login switching (`agy acp --login` paste-code, Windows Credential Manager
//!   `gemini:antigravity` swap, DPAPI vault, and silent `agy usage` quota reading).
//!
//! Legacy profiles are read only to exclude their windows from main-app restarts.
pub mod auth_flow;
pub mod auto;
pub mod cli;
pub mod cred;
pub mod vault;
use crate::{
    auth::{ms, text},
    engine::{answer, Answer, Core},
    store, Result,
};
pub use auth_flow::{AuthFlow, GravityEvent};
pub use auto::GravityAuto;
use cogravity_core as co;
use serde::Deserialize;
use serde_json::{json, Value as V};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Deserialize, Debug)]
pub struct Space {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub archived: bool,
}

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

fn sync_updated_vault_credential(
    account: &mut vault::VaultAccount,
    updated_raw: Option<&zeroize::Zeroizing<String>>,
) {
    let Some(raw) = updated_raw else {
        return;
    };
    let Ok(parsed) = cred::parse_native_credential(raw) else {
        return;
    };
    let same = (account.subject.is_some() && account.subject.as_deref() == parsed.subject())
        || (account.email.is_some()
            && parsed.best_email().is_some()
            && account
                .email
                .as_deref()
                .unwrap()
                .eq_ignore_ascii_case(parsed.best_email().unwrap())
            && (account.subject.is_none() || parsed.subject().is_none()))
        || account.digest == parsed.digest;
    if same {
        vault::sync_credential(account, &parsed);
    }
}

impl Core {
    fn gravity_root(&self) -> Result<PathBuf> {
        if self.store.profile.isolated {
            return Err("隔离环境禁止操作客户端。".into());
        }
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("找不到本地应用目录。")?;
        Ok(local.join("Coding Auth").join("Antigravity"))
    }

    fn gravity_home(&self) -> Result<PathBuf> {
        std::env::home_dir()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "找不到用户主目录。".into())
    }

    fn resolve_gravity_exe() -> Option<PathBuf> {
        co::resolve_antigravity_exe(None).ok().filter(|p| {
            p.is_absolute()
                && p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Antigravity.exe"))
        })
    }

    fn emit_gravity_changed(&self) {
        let _ = self.menu();
        let _ = self.ui("emit", json!(["*","state:changed",{"scope":"gravity"}]));
    }

    fn ensure_cli(&mut self, force: bool) -> cli::CliInfo {
        if force || self.gravity_cli.is_none() {
            self.gravity_cli = Some(cli::probe_cli());
        }
        self.gravity_cli.clone().unwrap_or_default()
    }

    pub fn start_gravity_watchers(&mut self) {
        if self.store.profile.isolated {
            return;
        }
        if !self.gravity_auto.probes_cleaned {
            self.gravity_auto.probes_cleaned = true;
            if let Ok(root) = self.gravity_root() {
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
        if self.gravity_auto.cached_usage.is_none()
            && (self.gravity_auto.watch_root_started || self.gravity_auto.watch_conv_started)
        {
            if let (Ok(root), Ok(Some(current))) =
                (self.gravity_root(), cred::read_native_credential(&home))
            {
                if let Ok(vault) = vault::load(&root) {
                    if let Some(idx) = vault::find_matching(&vault, &current) {
                        self.gravity_auto.cached_usage = vault.accounts[idx].usage.clone();
                    }
                }
            }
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
            .note_activity(now, debounce_ms, self.gravity_usage_jobs > 0);
    }

    fn spawn_gravity_usage_refresh(
        &mut self,
        cli_info: cli::CliInfo,
        account_id: Option<String>,
        digest: Option<String>,
    ) {
        if !cli_info.installed || !cli_info.supports_usage {
            return;
        }
        self.gravity_auto.clear_activity();
        if self.gravity_usage_jobs > 0 {
            self.gravity_auto.pending_refresh = Some((account_id, digest));
            return;
        }
        self.gravity_usage_jobs += 1;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = cli::fetch_usage(&cli_info);
            let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                GravityEvent::UsageUpdated {
                    account_id,
                    digest,
                    is_active_probe: true,
                    usage: result.ok(),
                    updated_raw: None,
                },
            )));
        });
    }

    fn spawn_gravity_backup_usage_refresh(
        &mut self,
        cli_info: cli::CliInfo,
        root: PathBuf,
        account: &vault::VaultAccount,
    ) {
        if !cli_info.installed || !cli_info.supports_usage || self.gravity_usage_jobs > 0 {
            return;
        }
        let Ok(cred) = vault::decrypt_credentials(account) else {
            self.gravity_auto.defer_backup_failure(&account.id, ms());
            return;
        };
        let account_id = Some(account.id.clone());
        let digest = Some(cred.digest);
        let raw_contents = cred.contents;
        self.gravity_usage_jobs += 1;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let (usage, updated_raw) =
                match cli::fetch_usage_for_credential(&cli_info, &root, &raw_contents) {
                    Ok(res) => (Some(res.usage), res.updated_raw),
                    Err(_) => (None, None),
                };
            let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                GravityEvent::UsageUpdated {
                    account_id,
                    digest,
                    is_active_probe: false,
                    usage,
                    updated_raw,
                },
            )));
        });
    }

    pub fn gravity_usage_async(&mut self, args: &V, reply: Option<Answer>) {
        let (root, home) = match self
            .gravity_root()
            .and_then(|r| Ok((r, self.gravity_home()?)))
        {
            Ok(pair) => pair,
            Err(e) => {
                answer(reply, Err(e));
                return;
            }
        };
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
        let requested_id = (!args[0].is_null())
            .then(|| text(&args[0]).trim().to_owned())
            .filter(|s| !s.is_empty());
        let vault = vault::load(&root).unwrap_or_default();
        let live_cred = cred::read_native_credential(&home).ok().flatten();
        let active_id = live_cred
            .as_ref()
            .and_then(|c| vault::find_matching(&vault, c).map(|i| vault.accounts[i].id.clone()));
        let use_active_native =
            requested_id.is_none() || requested_id.as_deref() == active_id.as_deref();

        if use_active_native {
            let started_id = active_id;
            let started_digest = live_cred.map(|c| c.digest);
            self.gravity_auto.clear_activity();
            self.gravity_usage_jobs += 1;
            let tx = self.tx.clone();
            thread::spawn(move || {
                let result = cli::fetch_usage(&cli_info).map(|usage| cli::IsolatedUsageResult {
                    usage,
                    updated_raw: None,
                });
                let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                    GravityEvent::ManualUsageCompleted {
                        account_id: started_id,
                        digest: started_digest,
                        is_active_probe: true,
                        result,
                        reply,
                    },
                )));
            });
            return;
        }

        let Some(target_id) = requested_id else {
            answer(reply, Err("找不到该账号。".into()));
            return;
        };
        let Some(account) = vault.accounts.iter().find(|a| a.id == target_id) else {
            answer(reply, Err("找不到该账号。".into()));
            return;
        };
        let cred = match vault::decrypt_credentials(account) {
            Ok(c) => c,
            Err(e) => {
                answer(reply, Err(e));
                return;
            }
        };
        let started_digest = Some(cred.digest);
        let raw_contents = cred.contents;
        self.gravity_usage_jobs += 1;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = cli::fetch_usage_for_credential(&cli_info, &root, &raw_contents);
            let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                GravityEvent::ManualUsageCompleted {
                    account_id: Some(target_id),
                    digest: started_digest,
                    is_active_probe: false,
                    result,
                    reply,
                },
            )));
        });
    }

    pub fn gravity_menu(&self) -> Result<V> {
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        let mut items = Vec::new();

        let vault = vault::load(&root).unwrap_or_default();
        let live_cred = cred::read_native_credential(&home).ok().flatten();
        let active_id = live_cred
            .as_ref()
            .and_then(|c| vault::find_matching(&vault, c).map(|i| vault.accounts[i].id.clone()))
            .or_else(|| vault.selected_account_id.clone());

        for account in &vault.accounts {
            items.push(json!({
                "kind": "switch",
                "id": account.id,
                "name": account.display_name,
                "isActive": active_id.as_deref() == Some(account.id.as_str()),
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
        Ok(json!(items))
    }

    fn build_gravity_auth_state(&mut self, force_cli: bool) -> Result<V> {
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        if force_cli {
            self.gravity_auto.reset_backoff();
        }
        let cli_info = self.ensure_cli(force_cli);
        let exe = Self::resolve_gravity_exe();
        let spaces = load(&root)?;
        let main_running = exe
            .as_ref()
            .is_some_and(|p| scan(&root, &spaces, p).main_running);

        let mut vault = vault::load(&root)?;
        let mut current_error: Option<String> = None;
        let current_cred = match cred::read_native_credential(&home) {
            Ok(c) => c,
            Err(e) => {
                current_error = Some(e.message);
                None
            }
        };

        let mut active_account_id: Option<String> = None;
        let mut vault_dirty = false;
        if let Some(ref current) = current_cred {
            if let Some(idx) = vault::find_matching(&vault, current) {
                let id = vault.accounts[idx].id.clone();
                active_account_id = Some(id);
                self.gravity_auto.cached_usage = vault.accounts[idx].usage.clone();
                if vault::sync_credential(&mut vault.accounts[idx], current) {
                    vault_dirty = true;
                }
            } else {
                self.gravity_auto.cached_usage = None;
            }
        } else {
            self.gravity_auto.cached_usage = None;
        }
        if vault_dirty {
            let _ = vault::save(&root, &vault);
        }

        let desktop_label = label(&self.store.profile.app_data.join("Antigravity"));
        let current_json = match (&current_cred, current_error) {
            (Some(c), _) => json!({
                "signedIn": true,
                "email": c.best_email().map(str::to_owned).or(desktop_label),
                "subject": c.subject(),
                "tier": c.tier,
                "authMethod": c.auth_method,
                "hasRefreshToken": c.refresh_token.is_some(),
                "expiresAt": c.expires_at,
                "matchedAccountId": active_account_id,
                "error": V::Null,
            }),
            (None, Some(err)) => json!({
                "signedIn": false,
                "email": desktop_label,
                "subject": V::Null,
                "tier": V::Null,
                "authMethod": "",
                "matchedAccountId": V::Null,
                "error": err,
            }),
            (None, None) => json!({
                "signedIn": false,
                "email": desktop_label,
                "subject": V::Null,
                "tier": V::Null,
                "authMethod": "",
                "matchedAccountId": V::Null,
                "error": V::Null,
            }),
        };

        let accounts: Vec<V> = vault
            .accounts
            .iter()
            .map(|a| vault::account_view(a, active_account_id.as_deref()))
            .collect();

        Ok(json!({
            "cli": cli_info,
            "desktop": {
                "installed": exe.is_some(),
                "running": main_running,
            },
            "current": current_json,
            "accounts": accounts,
            "activeAccountId": active_account_id,
            "selectedAccountId": vault.selected_account_id,
            "login": self.gravity_flow.view(),
            "usageBusy": self.gravity_usage_jobs > 0,
            "restartAfterSwitch": self.store.setting("restartAfterSwitch") != false,
        }))
    }

    pub fn gravity_auth(&mut self, op: &str, args: &V) -> Result<V> {
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        match op {
            "gravity:auth-state" => self.build_gravity_auth_state(args[0] == true),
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
                let (saved_id, _) =
                    vault::upsert_account(&mut vault, &current, label_arg, None, None, true)?;
                vault::save(&root, &vault)?;
                self.gravity_auto.reset_backoff();
                let cli_info = self.ensure_cli(false);
                self.spawn_gravity_usage_refresh(
                    cli_info,
                    Some(saved_id),
                    Some(current.digest.clone()),
                );
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false)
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

                // Snapshot and save current login first so adding another account never loses it.
                let mut restore_before = None;
                if let Some((raw, _)) = cred::read_native_raw(&home)? {
                    if let Ok(mut current) = cred::parse_native_credential(&raw) {
                        if current.subject().is_none() || current.best_email().is_none() {
                            if let Ok(id) = cred::fetch_google_identity(&current.access_token) {
                                current.identity = Some(id);
                            }
                        }
                        let mut vault = vault::load(&root)?;
                        let (active_id, _) =
                            vault::upsert_account(&mut vault, &current, None, None, None, false)?;
                        vault::save(&root, &vault)?;
                        let reauth_active = target_id.as_deref() == Some(active_id.as_str());
                        if !reauth_active {
                            restore_before = Some(raw);
                        }
                    }
                }

                let view = self.gravity_flow.start(
                    cli_info,
                    home,
                    label_arg,
                    target_id,
                    restore_before,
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
                self.build_gravity_auth_state(false)
            }
            "gravity:auth-delete" => {
                let _ = self.cancel_gravity_countdown(false);
                let mut vault = vault::load(&root)?;
                vault::delete_account(&mut vault, text(&args[0]))?;
                vault::save(&root, &vault)?;
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false)
            }
            "gravity:restart" => {
                let _ = self.cancel_gravity_countdown(false);
                let exe = Self::resolve_gravity_exe().ok_or("未找到 Antigravity 桌面版。")?;
                let spaces = load(&root)?;
                auth_flow::stop_primary_antigravity(&root, &spaces, &exe)?;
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
        let root = self.gravity_root()?;
        let home = self.gravity_home()?;
        let mut vault = vault::load(&root)?;
        let target_idx = vault
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or("找不到该账号。")?;
        let target_cred = vault::decrypt_credentials(&vault.accounts[target_idx])?;
        let target_digest = target_cred.digest.clone();

        let prev_raw = cred::read_native_raw(&home)?.map(|(raw, _)| raw);
        let prev_cred = prev_raw
            .as_deref()
            .and_then(|raw| cred::parse_native_credential(raw).ok());
        if let Some(ref prev) = prev_cred {
            if let Some(prev_idx) = vault::find_matching(&vault, prev) {
                vault::sync_credential(&mut vault.accounts[prev_idx], prev);
            } else {
                // Preserve an unsaved live Antigravity login in the vault before overwriting it.
                let _ = vault::upsert_account(&mut vault, prev, None, None, None, false);
            }
        }

        let exe = Self::resolve_gravity_exe();
        let spaces = load(&root)?;
        if restart {
            if let Some(ref exe_path) = exe {
                auth_flow::stop_primary_antigravity(&root, &spaces, exe_path)?;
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
                    if let Some(prev_idx) = vault::find_matching(&vault, after) {
                        vault::sync_credential(&mut vault.accounts[prev_idx], after);
                    }
                    live_raw
                }
                _ => return Err(cred::CREDENTIAL_CONFLICT.into()),
            }
        };

        cred::compare_and_write_native(
            &home,
            &target_cred.contents,
            expected_raw.as_deref().map(String::as_str),
        )?;

        vault.selected_account_id = Some(id.to_owned());
        vault::save(&root, &vault)?;
        self.gravity_auto.cached_usage = vault.accounts[target_idx].usage.clone();
        self.gravity_auto.reset_backoff();
        self.gravity_auto.clear_activity();

        if restart {
            if let Some(ref exe_path) = exe {
                launch_primary(exe_path)?;
            }
        }

        let cli_info = self.ensure_cli(false);
        self.spawn_gravity_usage_refresh(cli_info, Some(id.to_owned()), Some(target_digest));
        self.emit_gravity_changed();
        self.build_gravity_auth_state(false)
    }

    pub fn gravity_tick(&mut self, elapsed: i64) {
        if self.store.profile.isolated {
            return;
        }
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
        if self.gravity_flow.busy() || self.gravity_usage_jobs > 0 {
            return;
        }
        let auto_refresh = self.store.setting("autoRefreshQuota") != false;
        let auto_switch = self.store.setting("autoSwitchOnLimit") == true;
        if !auto_refresh && !auto_switch {
            self.gravity_auto.clear_activity();
            return;
        }
        if t < self.gravity_auto.backoff_until {
            return;
        }
        let periodic_due = auto_refresh && t >= self.gravity_auto.next_refresh;
        let (cooldown_ms, _) =
            auto::activity_cadence(self.gravity_auto.cached_usage.as_ref(), auto_switch, t);
        let activity_due = self.gravity_auto.activity_ready(t, cooldown_ms);
        if !periodic_due && !activity_due {
            if auto_refresh && t >= self.gravity_auto.next_backup_scan {
                self.gravity_auto.next_backup_scan = t + auto::BACKUP_SCAN_INTERVAL_MS;
                let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) else {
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
                let active_id = cred::read_native_credential(&home)
                    .ok()
                    .flatten()
                    .and_then(|c| {
                        vault::find_matching(&vault, &c).map(|i| vault.accounts[i].id.clone())
                    });
                if let Some(backup_id) = self.gravity_auto.next_due_backup(
                    &vault.accounts,
                    active_id.as_deref(),
                    t,
                    auto::jitter,
                ) {
                    if let Some(account) = vault.accounts.iter().find(|a| a.id == backup_id) {
                        self.gravity_auto
                            .schedule_backup(account, t, false, auto::jitter);
                        self.spawn_gravity_backup_usage_refresh(cli_info, root, account);
                    }
                }
            }
            return;
        }
        self.gravity_auto.clear_activity();
        let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) else {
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
        let Ok(Some(current)) = cred::read_native_credential(&home) else {
            self.gravity_auto.cached_usage = None;
            self.gravity_auto.next_refresh = t + 900_000;
            self.gravity_auto.backoff_until = t + 300_000;
            return;
        };
        let vault = vault::load(&root).unwrap_or_default();
        let matched_idx = vault::find_matching(&vault, &current);
        let matched_id = matched_idx.map(|i| vault.accounts[i].id.clone());
        let cached_usage = matched_idx.and_then(|i| vault.accounts[i].usage.as_ref());
        self.gravity_auto.cached_usage = cached_usage.cloned();
        self.gravity_auto.next_refresh = auto::next_refresh_at(cached_usage, t, auto::jitter);
        self.spawn_gravity_usage_refresh(cli_info, matched_id, Some(current.digest));
    }

    fn maybe_warn_gravity_switch(
        &mut self,
        usage: &vault::UsageSnapshot,
        expected_id: Option<&str>,
        expected_digest: Option<&str>,
    ) {
        if self.store.profile.isolated
            || self.store.setting("autoSwitchOnLimit") != true
            || self.recovery.counting()
            || self.gravity_auto.counting()
            || self.gravity_flow.busy()
            || self.login.busy()
        {
            return;
        }
        let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) else {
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
        // Ignore stale usage results if the active Antigravity account changed while `agy usage` was running.
        let still_matches = match (expected_id, expected_digest) {
            (Some(id), _) => source.id == id,
            (None, Some(d)) => current.digest == d || source.digest == d,
            (None, None) => true,
        };
        if !still_matches {
            return;
        }
        let now = ms();
        self.gravity_auto.reconcile_recovery(&source.id, usage, now);
        let Some(depletion_key) = auto::active_depletion_key(&source.id, usage, now) else {
            return;
        };
        if self.gravity_auto.is_dismissed(&depletion_key) {
            return;
        }
        let Some(target) = auto::select_candidate(&vault.accounts, &source.id, now) else {
            return;
        };
        let seconds = self
            .store
            .setting("autoSwitchCountdownSeconds")
            .as_u64()
            .filter(|n| (1..=300).contains(n))
            .unwrap_or(30);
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
                Instant::now() + Duration::from_secs(w.details["seconds"].as_u64().unwrap_or(30)),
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
        self.gravity_auto.dismiss(w.depletion_key);
        if self.store.setting("autoSwitchOnLimit") != true || self.gravity_flow.busy() {
            return;
        }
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
        if !still_source {
            return;
        }
        let restart = self.store.setting("restartAfterSwitch") != false;
        if let Err(err) = self.switch_gravity_account(&w.target_id, restart) {
            eprintln!("Antigravity auto-switch failed: {}", err.message);
        }
    }

    fn flush_pending_gravity_refresh(&mut self) {
        if self.gravity_usage_jobs > 0 || self.gravity_flow.busy() {
            return;
        }
        let Some((account_id, digest)) = self.gravity_auto.pending_refresh.take() else {
            return;
        };
        let cli_info = self.ensure_cli(false);
        self.spawn_gravity_usage_refresh(cli_info, account_id, digest);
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
                match result {
                    Ok(done) => {
                        let email = done.credential.best_email().map(str::to_owned);
                        let label = self.gravity_flow.label.clone();
                        let target_id = self.gravity_flow.target_id.clone();
                        if let Ok(root) = self.gravity_root() {
                            if let Ok(mut vault) = vault::load(&root) {
                                let completed_usage = done.usage.clone();
                                match vault::upsert_account(
                                    &mut vault,
                                    &done.credential,
                                    label.as_deref(),
                                    target_id.as_deref(),
                                    done.usage,
                                    !done.restored_previous,
                                ) {
                                    Ok(_) => {
                                        if let Err(e) = vault::save(&root, &vault) {
                                            self.gravity_flow.fail(flow_id, e.message);
                                        } else {
                                            self.gravity_flow.finish(
                                                flow_id,
                                                email,
                                                done.restored_previous,
                                            );
                                            self.gravity_auto.reset_backoff();
                                            if !done.restored_previous {
                                                self.gravity_auto.cached_usage = completed_usage;
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        self.gravity_flow.fail(flow_id, e.message);
                                    }
                                }
                            } else {
                                self.gravity_flow
                                    .fail(flow_id, "无法读取 Antigravity 账号库。".to_owned());
                            }
                        } else {
                            self.gravity_flow
                                .fail(flow_id, "找不到本地应用目录。".to_owned());
                        }
                        self.emit_gravity_changed();
                    }
                    Err(msg) => {
                        if self.gravity_flow.fail(flow_id, msg) {
                            self.emit_gravity_changed();
                        }
                    }
                }
            }
            GravityEvent::UsageUpdated {
                account_id,
                digest,
                is_active_probe,
                usage,
                updated_raw,
            } => {
                self.gravity_usage_jobs = self.gravity_usage_jobs.saturating_sub(1);
                let now = ms();
                let mut active_matches = false;
                if let Some(ref usage) = usage {
                    if is_active_probe {
                        self.gravity_auto.record_success(now);
                    }
                    if let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) {
                        if let Ok(mut vault) = vault::load(&root) {
                            let idx = account_id
                                .as_deref()
                                .and_then(|id| vault.accounts.iter().position(|a| a.id == id))
                                .or_else(|| {
                                    digest.as_deref().and_then(|d| {
                                        vault.accounts.iter().position(|a| a.digest == d)
                                    })
                                });
                            if let Some(i) = idx {
                                vault.accounts[i].usage = Some(usage.clone());
                                if !is_active_probe {
                                    sync_updated_vault_credential(
                                        &mut vault.accounts[i],
                                        updated_raw.as_ref(),
                                    );
                                    self.gravity_auto.schedule_backup(
                                        &vault.accounts[i],
                                        now,
                                        false,
                                        auto::jitter,
                                    );
                                }
                                let _ = vault::save(&root, &vault);
                                self.gravity_auto.reconcile_recovery(
                                    &vault.accounts[i].id,
                                    usage,
                                    now,
                                );
                            }
                            if is_active_probe {
                                if let Ok(Some(current)) = cred::read_native_credential(&home) {
                                    let live_id = vault::find_matching(&vault, &current)
                                        .map(|i| vault.accounts[i].id.as_str());
                                    active_matches =
                                        match (account_id.as_deref(), digest.as_deref()) {
                                            (Some(id), _) => live_id == Some(id),
                                            (None, Some(d)) => current.digest == d,
                                            (None, None) => true,
                                        };
                                }
                            }
                        }
                    }
                    if active_matches {
                        self.gravity_auto.cached_usage = Some(usage.clone());
                        self.gravity_auto.next_refresh =
                            auto::next_refresh_at(Some(usage), now, auto::jitter);
                    }
                } else if is_active_probe {
                    self.gravity_auto.record_failure(now);
                } else if let Some(ref id) = account_id {
                    self.gravity_auto.defer_backup_failure(id, now);
                }
                self.emit_gravity_changed();
                if is_active_probe {
                    if let Some(ref usage) = usage {
                        self.maybe_warn_gravity_switch(
                            usage,
                            account_id.as_deref(),
                            digest.as_deref(),
                        );
                    }
                }
                self.flush_pending_gravity_refresh();
            }
            GravityEvent::ManualUsageCompleted {
                account_id,
                digest,
                is_active_probe,
                result,
                reply,
            } => {
                self.gravity_usage_jobs = self.gravity_usage_jobs.saturating_sub(1);
                let now = ms();
                match result {
                    Ok(isolated) => {
                        let usage = isolated.usage;
                        if is_active_probe {
                            self.gravity_auto.record_success(now);
                        }
                        let mut active_matches = false;
                        if let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) {
                            if let Ok(mut vault) = vault::load(&root) {
                                let live_cred = cred::read_native_credential(&home).ok().flatten();
                                let live_idx = live_cred
                                    .as_ref()
                                    .and_then(|c| vault::find_matching(&vault, c));
                                let target_idx = account_id
                                    .as_deref()
                                    .and_then(|id| vault.accounts.iter().position(|a| a.id == id))
                                    .or_else(|| {
                                        digest.as_deref().and_then(|d| {
                                            vault.accounts.iter().position(|a| a.digest == d)
                                        })
                                    })
                                    .or_else(|| is_active_probe.then_some(live_idx).flatten());
                                if let Some(idx) = target_idx {
                                    vault.accounts[idx].usage = Some(usage.clone());
                                    if !is_active_probe {
                                        sync_updated_vault_credential(
                                            &mut vault.accounts[idx],
                                            isolated.updated_raw.as_ref(),
                                        );
                                        self.gravity_auto.schedule_backup(
                                            &vault.accounts[idx],
                                            now,
                                            false,
                                            auto::jitter,
                                        );
                                    }
                                    let _ = vault::save(&root, &vault);
                                    self.gravity_auto.reconcile_recovery(
                                        &vault.accounts[idx].id,
                                        &usage,
                                        now,
                                    );
                                    active_matches = is_active_probe && live_idx == Some(idx);
                                } else if is_active_probe
                                    && live_idx.is_none()
                                    && live_cred.as_ref().is_some_and(|c| {
                                        digest.as_deref() == Some(c.digest.as_str())
                                    })
                                {
                                    active_matches = true;
                                }
                            }
                        }
                        if active_matches {
                            self.gravity_auto.cached_usage = Some(usage.clone());
                            self.gravity_auto.next_refresh =
                                auto::next_refresh_at(Some(&usage), now, auto::jitter);
                        }
                        self.emit_gravity_changed();
                        answer(
                            reply,
                            Ok(json!({
                                "usage": usage.clone(),
                                "accountId": account_id,
                            })),
                        );
                        if is_active_probe {
                            self.maybe_warn_gravity_switch(
                                &usage,
                                account_id.as_deref(),
                                digest.as_deref(),
                            );
                        }
                    }
                    Err(e) => {
                        if is_active_probe {
                            self.gravity_auto.record_failure(now);
                        } else if let Some(ref id) = account_id {
                            self.gravity_auto.defer_backup_failure(id, now);
                        }
                        self.emit_gravity_changed();
                        answer(reply, Err(e));
                    }
                }
                self.flush_pending_gravity_refresh();
            }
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
