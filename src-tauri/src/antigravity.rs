//! Windows Antigravity manager:
//! - Orca-inspired shared login switching (`agy acp --login` paste-code, Windows Credential Manager
//!   `gemini:antigravity` swap, DPAPI vault, and silent `agy usage` quota reading).
//!
//! Legacy profiles are read only to exclude their windows from main-app restarts.
pub mod auth_flow;
pub mod cli;
pub mod cred;
pub mod vault;
use crate::{
    auth::text,
    engine::{answer, Answer, Core},
    store, Result,
};
pub use auth_flow::{AuthFlow, GravityEvent};
use cogravity_core as co;
use serde::Deserialize;
use serde_json::{json, Value as V};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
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

    fn spawn_gravity_usage_refresh(
        &mut self,
        cli_info: cli::CliInfo,
        account_id: Option<String>,
        digest: Option<String>,
    ) {
        if self.gravity_usage_jobs > 0 || !cli_info.installed || !cli_info.supports_usage {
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
                    usage: result.ok(),
                },
            )));
        });
    }

    pub fn gravity_usage_async(&mut self, reply: Option<Answer>) {
        if let Err(e) = self.gravity_root().and_then(|_| self.gravity_home()) {
            answer(reply, Err(e));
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
        self.gravity_usage_jobs += 1;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = cli::fetch_usage(&cli_info);
            let _ = tx.send(crate::engine::Event::Gravity(Box::new(
                GravityEvent::ManualUsageCompleted { result, reply },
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
                if vault::sync_credential(&mut vault.accounts[idx], current) {
                    vault_dirty = true;
                }
            }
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
                if self.gravity_flow.busy() {
                    return Err("请先完成或取消当前的登录流程。".into());
                }
                let id = text(&args[0]);
                let restart = args[1] != false;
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

                if restart {
                    if let Some(ref exe_path) = exe {
                        launch_primary(exe_path)?;
                    }
                }

                let cli_info = self.ensure_cli(false);
                self.spawn_gravity_usage_refresh(
                    cli_info,
                    Some(id.to_owned()),
                    Some(target_digest),
                );
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false)
            }
            "gravity:auth-rename" => {
                let mut vault = vault::load(&root)?;
                vault::rename_account(&mut vault, text(&args[0]), text(&args[1]))?;
                vault::save(&root, &vault)?;
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false)
            }
            "gravity:auth-delete" => {
                let mut vault = vault::load(&root)?;
                vault::delete_account(&mut vault, text(&args[0]))?;
                vault::save(&root, &vault)?;
                self.emit_gravity_changed();
                self.build_gravity_auth_state(false)
            }
            "gravity:restart" => {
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
                usage,
            } => {
                self.gravity_usage_jobs = self.gravity_usage_jobs.saturating_sub(1);
                if let Some(usage) = usage {
                    if let Ok(root) = self.gravity_root() {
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
                                vault.accounts[i].usage = Some(usage);
                                let _ = vault::save(&root, &vault);
                            }
                        }
                    }
                }
                self.emit_gravity_changed();
            }
            GravityEvent::ManualUsageCompleted { result, reply } => {
                self.gravity_usage_jobs = self.gravity_usage_jobs.saturating_sub(1);
                match result {
                    Ok(usage) => {
                        if let (Ok(root), Ok(home)) = (self.gravity_root(), self.gravity_home()) {
                            if let (Ok(mut vault), Ok(Some(current))) =
                                (vault::load(&root), cred::read_native_credential(&home))
                            {
                                if let Some(idx) = vault::find_matching(&vault, &current) {
                                    vault.accounts[idx].usage = Some(usage.clone());
                                    let _ = vault::save(&root, &vault);
                                }
                            }
                        }
                        self.emit_gravity_changed();
                        answer(reply, Ok(json!({"usage": usage})));
                    }
                    Err(e) => {
                        self.emit_gravity_changed();
                        answer(reply, Err(e));
                    }
                }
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
