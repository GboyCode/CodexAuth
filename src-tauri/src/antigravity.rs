//! Windows Antigravity manager:
//! - Orca-inspired shared login switching (`agy acp --login` paste-code, Windows Credential Manager
//!   `gemini:antigravity` swap, DPAPI vault, and silent `agy usage` quota reading).
//! - CoGravity-adapted isolated profile launcher (https://keithli.com; see src/ui/CoGravity-LICENSE.txt)
//!   plus read-only cross-account conversation handoff.
pub mod auth_flow;
pub mod cli;
pub mod cred;
pub mod vault;
mod workspace;
use crate::{auth::text, engine::Core, store, Result};
pub use auth_flow::{AuthFlow, GravityEvent};
use cogravity_core as co;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as V};
use std::{
    env, fs,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Debug)]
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

fn save(root: &Path, spaces: &[Space]) -> Result<()> {
    fs::create_dir_all(root)?;
    store::atomic(
        &root.join("spaces.json"),
        &serde_json::to_string_pretty(spaces)?,
    )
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

// Keep files beneath a known local directory. Do not follow junctions created
// inside a profile, or link any of the user's real folders into the new home.
fn directory(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err("账号目录异常，已停止启动。".into());
    }
    Ok(path)
}

// CoGravity's isolated launch environment, without its global settings,
// shortcut management, shared folders, window styling or cache cleanup.
fn isolated_command(root: &Path, space: &Space, exe: &Path) -> Result<Command> {
    let id = space.id.to_string();
    let base = directory(root, &id)?;
    let home = directory(&base, "home")?;
    let data = directory(&base, "user-data")?;
    let gemini = directory(&home, ".gemini")?;
    let app = directory(&gemini, "antigravity")?;
    for parent in [&gemini, &app] {
        let cache = directory(parent, "cache")?;
        for marker in ["jetski-standalone", "antigravity", "jetski-cli"] {
            let file = cache.join(format!("{marker}-keyring-unavailable"));
            let mut tmp = tempfile::NamedTempFile::new_in(&cache)?;
            std::io::Write::write_all(&mut tmp, b"2099-01-01T00:00:00Z\n")?;
            tmp.as_file()
                .set_modified(UNIX_EPOCH + Duration::from_secs(4_070_908_800))?;
            tmp.persist(file).map_err(|e| e.error)?;
        }
    }
    let settings = data.join("app_storage.json");
    if !settings.try_exists()? {
        crate::data::write(
            &settings,
            br#"{"runInBackground":"false","autoCheckForUpdates":"false"}"#,
            true,
        )?;
    }
    let mut cmd = Command::new(exe);
    let path = home.to_str().ok_or("账号目录无效。")?;
    if path.as_bytes().get(1) != Some(&b':') {
        return Err("请选择本地磁盘。".into());
    }
    cmd.arg(format!("--user-data-dir={}", data.display()))
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("HOMEDRIVE", &path[..2])
        .env("HOMEPATH", &path[2..])
        .env("SSH_CONNECTION", "127.0.0.1 50000 127.0.0.1 22")
        .env("SSH_CLIENT", "127.0.0.1 50000 22")
        .env("COGRAVITY_SPACE", id);
    Ok(cmd)
}

fn launch(root: &Path, spaces: &[Space], id: &str, exe: &Path) -> Result<()> {
    let mut cmd = if id == "primary" {
        Command::new(exe)
    } else {
        let space = spaces
            .iter()
            .find(|s| !s.archived && s.id.to_string() == id)
            .ok_or("找不到该账号。")?;
        let live = scan(root, spaces, exe);
        if let Some(running) = live.spaces.get(id) {
            if co::focus_process_window(running.root_pid) || co::focus_space_window(root, id) {
                return Ok(());
            }
            return Err("窗口正在启动或已在后台运行，请稍后再试。".into());
        }
        isolated_command(root, space, exe)?
    };
    cmd.current_dir(exe.parent().ok_or("应用目录无效。")?)
        .creation_flags(0x208)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Antigravity 启动失败，请检查安装。")?;
    Ok(())
}

fn edit(spaces: &mut Vec<Space>, action: &str, id: &str, value: &str) -> Result<String> {
    let name = value.trim();
    if matches!(action, "gravity:create" | "gravity:rename") {
        if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
            return Err("请输入 1 到 48 个字符的账号备注。".into());
        }
        if spaces
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name) && s.id.to_string() != id)
        {
            return Err("这个备注已使用，请换一个或恢复已归档的账号。".into());
        }
    }
    if action == "gravity:create" {
        let id = Uuid::new_v4();
        spaces.push(Space {
            id,
            name: name.into(),
            archived: false,
        });
        return Ok(id.to_string());
    }
    let space = spaces
        .iter_mut()
        .find(|s| s.id.to_string() == id)
        .ok_or("找不到该账号。")?;
    match action {
        "gravity:rename" => space.name = name.to_owned(),
        "gravity:archive" => space.archived = true,
        "gravity:restore" => space.archived = false,
        _ => return Err("操作无效。".into()),
    }
    Ok(id.to_owned())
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
        if self.gravity_usage_busy || !cli_info.installed || !cli_info.supports_usage {
            return;
        }
        self.gravity_usage_busy = true;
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

        if Self::resolve_gravity_exe().is_some() {
            if items.is_empty() {
                items.push(json!({
                    "kind": "open",
                    "id": "primary",
                    "name": self.tr("主账号", "Primary"),
                    "isActive": false,
                }));
            }
            for s in load(&root)?.into_iter().filter(|s| !s.archived) {
                items.push(json!({
                    "kind": "open",
                    "id": s.id.to_string(),
                    "name": format!("{} ({})", s.name, self.tr("独立窗口", "Window")),
                    "isActive": false,
                }));
            }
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
                active_account_id = Some(id.clone());
                if vault.accounts[idx].digest != current.digest {
                    if let Ok(cipher) = crate::crypto::Vault::open(false) {
                        if let Ok(enc) = cipher.protect(&current.contents) {
                            vault.accounts[idx].credentials_enc = enc;
                            vault.accounts[idx].digest = current.digest.clone();
                            vault.accounts[idx].updated_at = crate::auth::ms();
                            if let Some(email) = current.best_email() {
                                vault.accounts[idx].email = Some(email.to_owned());
                            }
                            if let Some(sub) = current.subject() {
                                vault.accounts[idx].subject = Some(sub.to_owned());
                            }
                            if let Some(tier) = &current.tier {
                                vault.accounts[idx].tier = Some(tier.clone());
                            }
                            vault_dirty = true;
                        }
                    }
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
            "usageBusy": self.gravity_usage_busy,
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
                if let Some(ref raw) = prev_raw {
                    if let Ok(prev_cred) = cred::parse_native_credential(raw) {
                        if let Some(prev_idx) = vault::find_matching(&vault, &prev_cred) {
                            if vault.accounts[prev_idx].digest != prev_cred.digest {
                                if let Ok(cipher) = crate::crypto::Vault::open(false) {
                                    if let Ok(enc) = cipher.protect(&prev_cred.contents) {
                                        vault.accounts[prev_idx].credentials_enc = enc;
                                        vault.accounts[prev_idx].digest = prev_cred.digest;
                                        vault.accounts[prev_idx].updated_at = crate::auth::ms();
                                    }
                                }
                            }
                        }
                    }
                }

                let exe = Self::resolve_gravity_exe();
                let spaces = load(&root)?;
                if restart {
                    if let Some(ref exe_path) = exe {
                        auth_flow::stop_primary_antigravity(&root, &spaces, exe_path)?;
                    }
                }

                cred::compare_and_write_native(
                    &home,
                    &target_cred.contents,
                    prev_raw.as_deref().map(String::as_str),
                )?;

                vault.selected_account_id = Some(id.to_owned());
                vault::save(&root, &vault)?;

                if restart {
                    if let Some(ref exe_path) = exe {
                        launch(&root, &spaces, "primary", exe_path)?;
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
            "gravity:auth-usage" => {
                let cli_info = self.ensure_cli(false);
                if !cli_info.installed {
                    return Err("尚未安装官方 Antigravity CLI (agy)，请先安装。".into());
                }
                if !cli_info.supports_usage {
                    return Err("当前 Antigravity CLI 版本过旧，请更新到 1.1.11 及以上。".into());
                }
                let usage = cli::fetch_usage(&cli_info)?;
                let mut vault = vault::load(&root)?;
                if let Ok(Some(current)) = cred::read_native_credential(&home) {
                    if let Some(idx) = vault::find_matching(&vault, &current) {
                        vault.accounts[idx].usage = Some(usage.clone());
                        vault::save(&root, &vault)?;
                    }
                }
                self.emit_gravity_changed();
                Ok(json!({"usage": usage}))
            }
            "gravity:restart" => {
                let exe = Self::resolve_gravity_exe().ok_or("未找到 Antigravity 桌面版。")?;
                let spaces = load(&root)?;
                auth_flow::stop_primary_antigravity(&root, &spaces, &exe)?;
                launch(&root, &spaces, "primary", &exe)?;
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
            GravityEvent::LoginCompleted { flow_id, result } => match result {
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
            },
            GravityEvent::UsageUpdated {
                account_id,
                digest,
                usage,
            } => {
                self.gravity_usage_busy = false;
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
        }
    }

    pub fn gravity(&self, op: &str, args: &V) -> Result<V> {
        let root = self.gravity_root()?;
        let mut spaces = load(&root)?;
        let exe = co::resolve_antigravity_exe(None).ok().filter(|p| {
            p.is_absolute()
                && p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Antigravity.exe"))
        });
        let id = text(&args[0]);
        if op == "gravity:list" {
            let live = exe
                .as_ref()
                .filter(|_| args[0] != true)
                .map(|p| scan(&root, &spaces, p));
            let mut items = vec![json!({"id":"primary","name":self.tr("主账号","Primary"),
                "email":label(&self.store.profile.app_data.join("Antigravity")),
                "running":live.as_ref().is_some_and(|l| l.main_running)})];
            for s in spaces {
                let key = s.id.to_string();
                items.push(json!({"id": key, "name":s.name, "archived":s.archived,
                    "email":label(&co::space_paths(&root,&key).user_data),
                    "running":live.as_ref().is_some_and(|l| l.spaces.contains_key(&key))}));
            }
            return Ok(json!({"installed":exe.is_some(), "accounts":items}));
        }
        if op == "gravity:open" {
            launch(
                &root,
                &spaces,
                id,
                exe.as_deref().ok_or("未找到 Antigravity 桌面版。")?,
            )?;
            return Ok(V::Null);
        }
        if op == "gravity:create" && exe.is_none() {
            return Err("未找到 Antigravity 桌面版。".into());
        }
        let key = edit(&mut spaces, op, id, text(&args[1]))?;
        save(&root, &spaces)?;
        let _ = self.menu();
        let _ = self.ui("emit", json!(["*","state:changed",{"scope":"gravity"}]));
        Ok(json!(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_keep_separate_homes_and_never_use_labels_as_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut spaces = Vec::new();
        let a = edit(&mut spaces, "gravity:create", "", "工作 / A").unwrap();
        let b = edit(&mut spaces, "gravity:create", "", "Personal").unwrap();
        assert_ne!(a, b);
        assert!(edit(&mut spaces, "gravity:create", "", " personal ").is_err());
        for s in &spaces {
            let cmd = isolated_command(root, s, Path::new("Antigravity.exe")).unwrap();
            let paths = co::space_paths(root, &s.id.to_string());
            let vars: std::collections::HashMap<_, _> = cmd.get_envs().collect();
            for k in ["HOME", "USERPROFILE"] {
                assert_eq!(vars[std::ffi::OsStr::new(k)], Some(paths.home.as_os_str()));
            }
            assert_eq!(
                cmd.get_args().next().unwrap().to_string_lossy(),
                format!("--user-data-dir={}", paths.user_data.display())
            );
            assert!(paths
                .home
                .join(".gemini/cache/jetski-standalone-keyring-unavailable")
                .is_file());
        }
        let data = co::space_paths(root, &a).user_data;
        fs::write(
            data.join("app_storage.json"),
            r#"{"agy.onboarding.lastLoginUsername":"test@example.com"}"#,
        )
        .unwrap();
        edit(&mut spaces, "gravity:rename", &a, "New name").unwrap();
        edit(&mut spaces, "gravity:archive", &a, "").unwrap();
        save(root, &spaces).unwrap();
        let mut restored = load(root).unwrap();
        assert!(launch(root, &restored, &a, Path::new("missing.exe")).is_err());
        edit(&mut restored, "gravity:restore", &a, "").unwrap();
        isolated_command(root, &restored[0], Path::new("Antigravity.exe")).unwrap();
        assert_eq!(label(&data).as_deref(), Some("test@example.com"));
        assert_eq!(label(&co::space_paths(root, &b).user_data), None);
        assert!(edit(&mut restored, "gravity:archive", "primary", "").is_err());
        assert!(edit(&mut restored, "gravity:rename", "../escape", "bad").is_err());
    }

    // Run explicitly on a Windows host with the desktop app installed.
    // Only the two temporary UUID profiles created here are closed.
    #[test]
    #[ignore = "opens two temporary Antigravity windows"]
    fn parallel_desktop_windows() {
        let tmp = tempfile::Builder::new()
            .prefix("Auth test ")
            .tempdir()
            .unwrap();
        let root = tmp.path();
        let exe = co::resolve_antigravity_exe(None).unwrap();
        let mut spaces = Vec::new();
        let a = edit(&mut spaces, "gravity:create", "", "Test A").unwrap();
        let b = edit(&mut spaces, "gravity:create", "", "Test B").unwrap();
        let result = (|| -> Result<()> {
            launch(root, &spaces, &a, &exe)?;
            launch(root, &spaces, &b, &exe)?;
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(500));
                if [&a, &b].iter().all(|id| {
                    let p = co::space_paths(root, id);
                    p.user_data.join("Local State").is_file()
                        && p.home.join(".gemini/antigravity-ide").is_dir()
                }) {
                    break;
                }
            }
            let live = scan(root, &spaces, &exe);
            if live.spaces.len() != 2 {
                return Err("Expected two instances.".into());
            }
            for id in [&a, &b] {
                let paths = co::space_paths(root, id);
                if !paths.user_data.join("Local State").is_file()
                    || !paths.home.join(".gemini/antigravity-ide").is_dir()
                {
                    return Err("Missing independent browser state or agent home.".into());
                }
            }
            for id in [&b, &a] {
                for _ in 0..40 {
                    if co::focus_process_window(live.spaces[id].root_pid) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                launch(root, &spaces, id, &exe)?;
            }
            let after = scan(root, &spaces, &exe);
            if after.spaces.get(&a).map(|p| p.root_pid) != Some(live.spaces[&a].root_pid) {
                return Err("Reopening replaced the first window.".into());
            }
            Ok(())
        })();
        for id in [&a, &b] {
            co::stop_space_by_id(root, id).unwrap();
        }
        result.unwrap();
    }

    #[test]
    fn refuses_redirected_home() {
        let root = tempfile::tempdir().unwrap();
        let mut spaces = vec![];
        let id = edit(&mut spaces, "gravity:create", "", "Test").unwrap();
        let dir = root.path().join(id);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("home"), b"keep").unwrap();
        assert!(isolated_command(root.path(), &spaces[0], Path::new("unused")).is_err());
        assert_eq!(fs::read(dir.join("home")).unwrap(), b"keep");
    }
}
