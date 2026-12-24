use crate::{
    data::{number, string},
    engine::{Engine, Event, Profile},
    tray, windows, Fail, Result,
};
use serde_json::{json, Value as V};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

type Resize = (
    String,
    PhysicalPosition<f64>,
    PhysicalPosition<i32>,
    PhysicalSize<u32>,
);
#[derive(Default)]
pub struct Shell {
    pub settings: Mutex<V>,
    pub menu: Mutex<V>,
    pub pinned: AtomicBool,
    pub collapsed: Mutex<Option<PhysicalPosition<i32>>>,
    pub resize: Mutex<Option<Resize>>,
    pub redock: AtomicBool,
    dialogs: Mutex<HashMap<String, (V, mpsc::Sender<usize>)>>,
    ready: AtomicBool,
    quitting: AtomicBool,
    exiting: AtomicBool,
    pub smoke: bool,
    pub preferences: std::sync::OnceLock<V>,
    pub pending_provider: Mutex<Option<String>>,
    pub pending_settings: AtomicBool,
    home: std::path::PathBuf,
    pub(crate) root: std::path::PathBuf,
}
impl Shell {
    pub fn finish(&self, id: &str, answer: Option<usize>) {
        if let Some((v, tx)) = self.dialogs.lock().unwrap().remove(id) {
            let _ = tx.send(
                answer
                    .filter(|&a| a < v["buttons"].as_array().map_or(0, Vec::len))
                    .unwrap_or(v["cancelId"].as_u64().unwrap_or(0) as usize),
            );
        }
    }
}
pub fn alert(app: &AppHandle, text: &str) {
    app.dialog().message(text).title("CapySwitch").show(|_| {});
}
fn confirm(app: &AppHandle, options: &V) -> Result<V> {
    let label = format!("message-{}", uuid::Uuid::new_v4());
    let mut data = options.clone();
    for name in ["defaultId", "cancelId", "primaryId"] {
        if data[name].is_null() {
            data[name] = json!(0)
        }
    }
    let (tx, rx) = mpsc::channel();
    let shell = app.state::<Shell>();
    shell
        .dialogs
        .lock()
        .unwrap()
        .insert(label.clone(), (data, tx));
    let view = windows::build(app, &label, "message-dialog.html")
        .inspect_err(|_| shell.finish(&label, None))?;
    let result = rx.recv_timeout(Duration::from_secs(300));
    shell.finish(&label, None);
    let _ = view.destroy();
    Ok(json!({"response":result.map_err(|_|"确认操作超时。")?}))
}
pub fn background(app: &AppHandle, op: &str, a: &V, home: &Path, root: &Path) -> Result<V> {
    match op {
        "message" => confirm(app, &a[0]),
        "pick" => {
            let dialog = app.dialog().file().set_title(string(&a[1])?);
            let kind = string(&a[0])?;
            let dialog = if kind == "directory" {
                dialog
            } else {
                dialog.add_filter("CapySwitch", &["codingauth", "codexauth"])
            };
            if kind == "save" {
                let file = dialog
                    .set_file_name(string(&a[2])?)
                    .blocking_save_file()
                    .and_then(|f| f.into_path().ok());
                return Ok(json!({"canceled":file.is_none(),"filePath":file}));
            }
            let selected = if kind == "directory" {
                dialog.blocking_pick_folder().map(|p| vec![p])
            } else {
                dialog.blocking_pick_files()
            };
            let paths: Vec<_> = selected
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| f.into_path().ok())
                .collect();
            Ok(json!({"canceled":paths.is_empty(),"filePaths":paths}))
        }
        "folder" => {
            let p = Path::new(string(&a[0])?).canonicalize()?;
            if !p.is_dir()
                || ![home, root]
                    .iter()
                    .any(|base| base.canonicalize().is_ok_and(|b| p == b))
            {
                return Err("目录未授权。".into());
            }
            app.opener()
                .open_path(p.to_string_lossy(), None::<&str>)
                .map_err(|_| "无法打开目录。")?;
            Ok(json!({"ok":true}))
        }
        "open" => {
            let u = tauri::Url::parse(string(&a[0])?).map_err(|_| "链接无效。")?;
            let allowed = match u.host_str() {
                Some("github.com") => {
                    u.path() == "/GboyCode/CodexAuth"
                        || u.path().starts_with("/GboyCode/CodexAuth/releases/")
                }
                Some("codexauth.toagi.cc") => u.path() == "/",
                Some("ryanlin.me") => u.path() == "/assets/contact/wechat-qr.png",
                Some("auth.openai.com" | "chatgpt.com") => true,
                Some("antigravity.google") => {
                    matches!(u.path(), "/docs/getting-started" | "/docs/getting-started/")
                }
                Some("accounts.google.com") => {
                    matches!(u.path(), "/o/oauth2/auth" | "/o/oauth2/v2/auth")
                }
                _ => false,
            };
            if !allowed
                || u.scheme() != "https"
                || !u.username().is_empty()
                || u.password().is_some()
                || u.port().is_some()
            {
                return Err("不支持的链接。".into());
            }
            app.opener()
                .open_url(u.as_str(), None::<&str>)
                .map_err(|_| "浏览器无法打开。")?;
            Ok(json!({"ok":true}))
        }
        _ => Err("无效操作。".into()),
    }
}
#[cfg(target_os = "macos")]
fn autostart(enabled: Option<bool>) -> Result<V> {
    use objc2_service_management::{SMAppService, SMAppServiceStatus as Status};
    // macOS 13+ requires user approval; never register again at startup.
    unsafe {
        let service = SMAppService::mainAppService();
        match enabled {
            Some(true)
                if service.status() != Status::Enabled
                    && service.status() != Status::RequiresApproval =>
            {
                service
                    .registerAndReturnError()
                    .map_err(|_| "无法注册登录项。")?
            }
            Some(false)
                if matches!(service.status(), Status::Enabled | Status::RequiresApproval) =>
            {
                service
                    .unregisterAndReturnError()
                    .map_err(|_| "无法注销登录项。")?
            }
            _ => {}
        }
        let status = match service.status() {
            Status::Enabled => "enabled",
            Status::RequiresApproval => "requires-approval",
            _ => "not-registered",
        };
        Ok(json!({"status":status,"openAtLogin":status=="enabled"}))
    }
}
#[cfg(windows)]
fn set_current_user_startup(name: &str, enabled: bool) -> Result<()> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
        RegKey,
    };
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let remove = |path: &str| -> Result<()> {
        match user
            .open_subkey_with_flags(path, KEY_SET_VALUE)
            .and_then(|key| key.delete_value(name))
        {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    };
    if !enabled {
        return remove(RUN);
    }
    // Only an explicit opt-in may undo a Task Manager override. The plugin's
    // dynamic write mode also targets the machine hive when elevated.
    let exe = std::env::current_exe()?;
    let cmd = format!(r#""{}" --capyswitch-startup"#, exe.display());
    user.create_subkey(RUN)?.0.set_value(name, &cmd)?;
    remove(APPROVED)
}

pub fn foreground(app: &AppHandle, op: &str, a: &V) -> Result<V> {
    match op {
        "tray" => tray::update(app, a)?,
        "emit" => {
            for (label, w) in app.webview_windows() {
                if label.starts_with("message-") {
                    continue;
                }
                if a[0] == "*" || a[0] == label {
                    let _ = windows::emit(&w, string(&a[1])?, &a[2]);
                }
            }
        }
        "autostart" => {
            #[cfg(target_os = "macos")]
            return autostart(a[0].as_bool());
            #[cfg(windows)]
            {
                use tauri_plugin_autostart::ManagerExt;
                let startup = app.autolaunch();
                if let Some(set) = a[0].as_bool() {
                    set_current_user_startup(&app.package_info().name, set)
                        .map_err(|_| "无法设置启动项。")?;
                }
                let enabled = startup.is_enabled().map_err(|_| "无法设置启动项。")?;
                return Ok(json!({"openAtLogin":enabled}));
            }
        }
        "visible" => {
            return Ok(json!(app
                .get_webview_window(string(&a[0])?)
                .is_some_and(|w| w.is_visible().unwrap_or(false))))
        }
        "countdown" => {
            let w = windows::build(app, "countdown", "recovery-countdown.html")?;
            windows::restore(&w, "recoveryCountdownPosition")?;
            return Ok(json!("countdown"));
        }
        "show" => app
            .get_webview_window("countdown")
            .ok_or("窗口不可用")?
            .show()?,
        "destroy" => {
            if let Some(w) = app.get_webview_window("countdown") {
                w.destroy()?;
            }
        }
        _ => return Err("无效的桌面操作。".into()),
    }
    Ok(V::Null)
}

fn permitted(label: &str, op: &str) -> bool {
    if label.starts_with("message-") {
        return matches!(
            op,
            "message:ready" | "message:present" | "message:choose" | "window:drag"
        );
    }
    if label == "countdown" {
        return matches!(
            op,
            "recovery-countdown:ready" | "recovery-countdown:cancel" | "window:drag" | "state:get"
        );
    }
    if !matches!(label, "main" | "widget") {
        return false;
    }
    match op {
        "provider:select"
        | "settings:resume"
        | "gravity:auth-state"
        | "gravity:auth-switch"
        | "gravity:auth-usage"
        | "gravity:restart" => true,
        "gravity:auth-retry"
        | "gravity:auth-save-current"
        | "gravity:auth-login-start"
        | "gravity:auth-login-submit"
        | "gravity:auth-login-cancel"
        | "gravity:auth-login-open"
        | "gravity:auth-rename"
        | "gravity:auth-delete" => label == "main",
        "gravity:open" => true,
        "app:version"
        | "updates:check"
        | "app:open-link"
        | "state:get"
        | "quota:get"
        | "account:check-quota"
        | "account:switch"
        | "account:reauth"
        | "account:reorder"
        | "codex:restart"
        | "window:show-main"
        | "window:hide-widget"
        | "window:show-widget" => true,
        "window:drag" => label == "widget" || cfg!(windows) && label == "main",
        "window:minimize"
        | "window:toggle-maximize"
        | "window:is-maximized"
        | "window:hide-main" => cfg!(windows) && label == "main",
        "window:get-widget-topmost"
        | "window:set-widget-topmost"
        | "window:fit-mac-panel"
        | "window:resize-widget-start"
        | "window:resize-widget-update"
        | "window:resize-widget-end"
        | "window:collapse-widget-dock"
        | "window:widget-pointer-enter"
        | "window:widget-pointer-leave" => label == "widget",
        "path:open"
        | "settings:update"
        | "account:import-current"
        | "account:login-start"
        | "account:login-link"
        | "account:login-open"
        | "account:login-cancel"
        | "account:export-portable"
        | "account:select-portable"
        | "account:cancel-portable"
        | "account:import-portable"
        | "account:import-codexauth"
        | "account:update"
        | "account:delete"
        | "quota:refresh-stale"
        | "dashboard:all-accounts" => label == "main",
        _ => false,
    }
}
fn valid(op: &str, a: &V) -> bool {
    if !a.as_array().is_some_and(|args| args.len() <= 2) || a.to_string().len() > 1024 * 1024 {
        return false;
    }
    match op {
        "updates:check" => a.as_array().is_some_and(Vec::is_empty),
        "provider:select" => matches!(a[0].as_str(), Some("codex" | "gravity")) && a[1].is_null(),
        "gravity:auth-state" => {
            (a[0].is_null() || a[0].is_boolean()) && (a[1].is_null() || a[1].is_boolean())
        }
        "gravity:auth-save-current" => a[0].is_null() || a[0].is_string(),
        "gravity:auth-login-start" => {
            (a[0].is_null() || a[0].is_string()) && (a[1].is_null() || a[1].is_string())
        }
        "gravity:auth-login-submit" => a[0].is_string() && a[1].is_null(),
        "gravity:auth-retry"
        | "gravity:auth-login-cancel"
        | "gravity:auth-login-open"
        | "gravity:restart"
        | "account:import-codexauth" => a[0].is_null() && a[1].is_null(),
        "gravity:auth-usage" => (a[0].is_null() || a[0].is_string()) && a[1].is_null(),
        "gravity:auth-switch" => a[0].is_string() && (a[1].is_null() || a[1].is_boolean()),
        "gravity:auth-rename" => a[0].is_string() && a[1].is_string(),
        "gravity:auth-delete" => a[0].is_string() && a[1].is_null(),
        "gravity:open" => a[0] == "primary" && a[1].is_null(),
        "settings:resume" => a
            .as_array()
            .is_some_and(|v| v.len() == 1 && v[0].is_boolean()),
        "settings:update" => a[0].as_object().is_some_and(|p| {
            p.iter().all(|(k, v)| match k.as_str() {
                "language" => v == "zh-CN" || v == "en",
                "trayQuotaMode" => matches!(v.as_str(), Some("follow" | "codex" | "gravity")),
                "launchAtLogin"
                | "autoSwitchOnLimit"
                | "autoResetOnWeeklyLimit"
                | "autoRefreshQuota"
                | "tokenKeepAlive"
                | "resumeOnSwitch"
                | "restartAfterSwitch" => v.is_boolean(),
                "switchOnExhaustion" => cfg!(windows) && v.is_boolean(),
                "autoSwitchCountdownSeconds" => v.as_u64().is_some_and(|n| n <= 300),
                _ => false,
            })
        }),
        "account:update" => {
            a[0].is_string()
                && a[1]
                    .as_object()
                    .is_some_and(|p| p.len() == 1 && a[1]["displayName"].is_string())
        }
        "account:reorder" => a[0].as_array().is_some_and(|p| p.iter().all(V::is_string)),
        "account:delete" => a[0].is_string() && crate::purge::confirmed(&a[1]),
        "account:reauth" => a[0].is_string() && a[1].is_boolean(),
        "account:switch" => {
            a[0].is_string()
                && a[1]["restartCodex"].is_boolean()
                && a[1]
                    .get("resumeTasks")
                    .is_none_or(|v| v.is_boolean() && (v == false || a[1]["restartCodex"] == true))
        }
        "account:check-quota" | "account:import-portable" => a[0].is_string(),
        "account:export-portable" => {
            a[0].is_string()
                && matches!(a[1].as_str(), Some("current" | "all" | "codex" | "gravity"))
        }
        "account:login-start" => {
            (a[0].is_null() || a[0].is_string()) && (a[1].is_null() || a[1].is_boolean())
        }
        "account:login-link" => a.as_array().is_some_and(Vec::is_empty),
        "account:import-current" => a[0].is_null() || a[0].is_string(),
        _ => true,
    }
}
#[tauri::command]
async fn bridge(window: WebviewWindow, op: String, args: V) -> std::result::Result<V, String> {
    handle(&window, &op, args).await.map_err(|e| e.message)
}
async fn handle(w: &WebviewWindow, op: &str, a: V) -> Result<V> {
    let app = w.app_handle();
    let shell = app.state::<Shell>();
    let label = w.label();
    if shell.smoke && op == "test:result" {
        if a[0] != true {
            eprintln!("Smoke failed in {label}: {}", a[1]);
            exit(app, 2);
        } else {
            println!("WebView passed: {label}");
            if label == "main" {
                windows::show(app, "widget")?;
            } else if label == "widget" {
                let handle = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let confirm_result = confirm(
                        &handle,
                        &json!({"title":"Test","message":"Verify","buttons":["Cancel","Continue"],"cancelId":0,"primaryId":1}),
                    );
                    if confirm_result.is_ok_and(|v| v["response"] == 1) {
                        println!("WebView passed: confirmation");
                        quit(&handle)
                    } else {
                        exit(&handle, 2)
                    }
                });
            }
        }
        return Ok(V::Null);
    }
    if !permitted(label, op) || !valid(op, &a) {
        return Err("操作未授权或参数错误。".into());
    }
    match op {
        "app:version" => return Ok(json!(env!("CARGO_PKG_VERSION"))),
        "app:open-link" | "path:open" => {
            let app = app.clone();
            if op == "app:open-link" && label == "main" && a[0] == "startup-settings" {
                let url = if cfg!(windows) {
                    "ms-settings:startupapps"
                } else {
                    "x-apple.systempreferences:com.apple.LoginItems-Settings.extension"
                };
                app.opener()
                    .open_url(url, None::<&str>)
                    .map_err(|_| "无法打开系统启动项设置。")?;
                return Ok(json!({"ok":true}));
            }
            let (kind, args) = if op == "app:open-link" {
                let url = match string(&a[0])? {
                    "website" => "https://codexauth.toagi.cc",
                    "github" => "https://github.com/GboyCode/CodexAuth",
                    "developer" => "https://ryanlin.me/assets/contact/wechat-qr.png",
                    "antigravity-cli" => "https://antigravity.google/docs/getting-started/?tab=cli",
                    _ => return Err("链接无效。".into()),
                };
                ("open", json!([url]))
            } else {
                ("folder", a)
            };
            let (home, root) = (shell.home.clone(), shell.root.clone());
            return tauri::async_runtime::spawn_blocking(move || {
                background(&app, kind, &args, &home, &root)
            })
            .await
            .map_err(|_| "无法打开。")?;
        }
        "message:ready" => {
            return shell
                .dialogs
                .lock()
                .unwrap()
                .get(label)
                .map(|(data, _)| data.clone())
                .ok_or("对话框已关闭。".into())
        }
        "message:present" => {
            w.set_size(LogicalSize::new(
                420.,
                a[0].as_f64().unwrap_or(240.).clamp(140., 800.),
            ))?;
            w.center()?;
            w.show()?;
            w.set_focus()?;
        }
        "message:choose" => shell.finish(label, Some(number(&a[0])? as usize)),
        "window:drag" => {
            if label != "widget" || !shell.pinned.load(Ordering::Relaxed) {
                w.start_dragging()?
            }
        }
        "window:minimize" => w.minimize()?,
        "window:hide-main" => windows::hide(w)?,
        "window:is-maximized" => return Ok(json!(w.is_maximized()?)),
        "window:toggle-maximize" => {
            if w.is_maximized()? {
                w.unmaximize()?
            } else {
                w.maximize()?
            }
        }
        "window:show-main" => {
            let provider = (label == "widget")
                .then(|| a[0].as_str())
                .flatten()
                .filter(|p| matches!(*p, "codex" | "gravity"))
                .map(str::to_owned);
            let existed = app.get_webview_window("main").is_some();
            if let Some(ref p) = provider {
                *shell.pending_provider.lock().unwrap() = Some(p.clone());
            }
            windows::show(app, "main")?;
            if existed {
                if let Some(p) = shell.pending_provider.lock().unwrap().take() {
                    if let Some(main) = app.get_webview_window("main") {
                        windows::emit(
                            &main,
                            "state:changed",
                            &json!({"scope":"provider", "provider":p}),
                        )?;
                    }
                }
            }
        }
        "window:show-widget" => {
            windows::show(app, "widget")?;
        }
        "window:hide-widget" => {
            if let Some(view) = app.get_webview_window("widget") {
                windows::hide(&view)?
            }
        }
        _ if op.starts_with("window:") => return windows::widget(w, op, &a),
        _ => {
            return app
                .state::<Engine>()
                .call(op, a)
                .await
                .map_err(|s| Fail::from(s.as_str()))
        }
    }
    Ok(json!({"ok":true}))
}
fn exit(app: &AppHandle, code: i32) {
    app.state::<Shell>().exiting.store(true, Ordering::SeqCst);
    let _ = app.state::<Engine>().0.send(Event::Stop);
    app.exit(code);
}
pub fn quit(app: &AppHandle) {
    let shell = app.state::<Shell>();
    if shell.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match app.state::<Engine>().call("shutdown", json!([])).await {
            Ok(_) => exit(&app, 0),
            Err(e) => {
                app.state::<Shell>().quitting.store(false, Ordering::SeqCst);
                alert(&app, &e);
            }
        }
    });
}
fn profile(test: Option<&Path>, verify: bool) -> Profile {
    let user = std::env::home_dir().expect("home directory");
    #[cfg(target_os = "macos")]
    let data = user.join("Library/Application Support");
    #[cfg(windows)]
    let data = std::path::PathBuf::from(std::env::var_os("APPDATA").expect("APPDATA"));
    let home = std::env::var("CODEX_HOME")
        .ok()
        .and_then(|s| {
            let p = s.trim();
            if p.is_empty() {
                None
            } else {
                Some(std::path::absolute(p).expect("CODEX_HOME"))
            }
        })
        .unwrap_or_else(|| user.join(".codex"));
    Profile {
        app_data: test.map_or(data, |p| p.join("app")),
        home: test.map_or(home, |p| p.join("home")),
        verify,
        isolated: test.is_some(),
        vault: None,
    }
}
fn verify_store() -> i32 {
    let e = Engine::start(None, profile(None, true));
    let answer = e.request("start", json!([])).blocking_recv();
    let _ = e.0.send(Event::Stop);
    match answer {
        Ok(Ok(v)) => {
            println!("Verified {} indexed accounts (read only).", v["count"]);
            0
        }
        _ => {
            eprintln!("Could not verify the existing credential store. No changes made.");
            1
        }
    }
}
// Keep the 0.2.x lock for our lifetime. Neither manager may rotate the
// same refresh token in parallel. Electron used a different process name.
fn lock_previous(app_data: &Path) -> Result<Option<std::fs::File>> {
    let dir = app_data.join("codex-auth-switcher");
    if !dir.try_exists()? {
        return Ok(None);
    }
    #[cfg(windows)]
    let running = crate::win_client::legacy_running()?;
    #[cfg(target_os = "macos")]
    let running = std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "CodexAuth Switch"])
        .output()?
        .status
        .code()
        != Some(1);
    let busy = "请先从托盘或菜单栏退出 CodexAuth Switch，再打开 CapySwitch。\nQuit CodexAuth Switch from the tray or menu bar before opening CapySwitch.";
    if running {
        return Err(busy.into());
    }
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".tauri.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| busy)?;
    if dir.join("switch.pending").try_exists()? {
        return Err("请先启动 CodexAuth 完成上次中断的切换，再退出并重新打开 CapySwitch。\nOpen CodexAuth to recover the interrupted switch, then quit it and reopen CapySwitch.".into());
    }
    Ok(Some(lock))
}
fn startup_error(app: &AppHandle, msg: &str) {
    if app.state::<Shell>().smoke {
        eprintln!("Smoke failed: {msg}");
        exit(app, 2);
        return;
    }
    let handle = app.clone();
    app.dialog()
        .message(msg)
        .title("CapySwitch")
        .show(move |_| exit(&handle, 1));
}
pub fn launch() {
    let has = |flag: &str| std::env::args_os().any(|arg| arg == flag);
    if has("--verify-store") {
        std::process::exit(verify_store())
    }
    let smoke = has("--smoke-test");
    let isolated = smoke || cfg!(debug_assertions);
    let temp = isolated.then(|| tempfile::tempdir().expect("isolated profile"));
    let profile = profile(temp.as_ref().map(|t| t.path()), false);
    let quiet = has("--capyswitch-startup") || has("--coding-auth-startup");
    let widget = has("--widget");
    let mut builder = tauri::Builder::default();
    if !isolated {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if app.state::<Shell>().ready.load(Ordering::SeqCst) {
                let _ = windows::show(app, "main");
            }
        }));
    }
    #[cfg(windows)]
    let builder = builder.plugin(
        tauri_plugin_autostart::Builder::new()
            .arg("--capyswitch-startup")
            .build(),
    );
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![bridge])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            #[cfg(target_os = "macos")]
            let quiet = quiet
                || objc2_foundation::NSAppleEventManager::sharedAppleEventManager()
                    .currentAppleEvent()
                    .is_some_and(|event| {
                        event.eventID() == u32::from_be_bytes(*b"oapp")
                            && event
                                .paramDescriptorForKeyword(u32::from_be_bytes(*b"prdt"))
                                .is_some_and(|value| {
                                    value.enumCodeValue() == u32::from_be_bytes(*b"lgit")
                                })
                    });
            let root = profile.root();
            let app_data = profile.app_data.clone();
            app.manage(Shell {
                smoke,
                root: root.clone(),
                home: profile.home.clone(),
                ..Default::default()
            });
            let app = app.handle().clone();
            app.manage(Engine::start(Some(app.clone()), profile));
            if smoke {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(25)).await;
                    eprintln!("WebView timed out");
                    exit(&handle, 2);
                });
            }
            tauri::async_runtime::spawn(async move {
                if !isolated {
                    match lock_previous(&app_data) {
                        Ok(lock) => {
                            app.manage(lock);
                        }
                        Err(e) => {
                            startup_error(&app, &e.message);
                            return;
                        }
                    }
                    let locked = crate::data::mkdir(&root).and_then(|_| {
                        let lock = std::fs::File::options()
                            .create(true)
                            .truncate(false)
                            .write(true)
                            .open(root.join(".tauri.lock"))?;
                        fs2::FileExt::try_lock_exclusive(&lock)?;
                        Ok(lock)
                    });
                    match locked {
                        Ok(file) => {
                            app.manage(file);
                            app.state::<Shell>()
                                .preferences
                                .get_or_init(|| crate::preferences::legacy(&app_data));
                        }
                        Err(_) => {
                            startup_error(&app, "无法锁定账号目录，请检查权限或其他运行实例。");
                            return;
                        }
                    }
                }
                match app.state::<Engine>().call("start", json!([quiet])).await {
                    Ok(_) => {
                        app.state::<Shell>().ready.store(true, Ordering::SeqCst);
                        if quiet && !smoke && cfg!(target_os = "macos") {
                            return;
                        }
                        let label = if widget || quiet { "widget" } else { "main" };
                        if windows::show(&app, label).is_err() {
                            startup_error(&app, "无法打开应用窗口。");
                        }
                    }
                    Err(e) => startup_error(&app, &e),
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Tauri initialization failed")
        .run(move |app, event| {
            let _keep_profile = &temp;
            match event {
                tauri::RunEvent::ExitRequested { api, .. }
                    if !app.state::<Shell>().exiting.load(Ordering::SeqCst) =>
                {
                    api.prevent_exit();
                    quit(app);
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. }
                    if app.state::<Shell>().ready.load(Ordering::SeqCst) =>
                {
                    let _ = windows::show(app, "main");
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_lock_blocks_both_launch_orders() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("codex-auth-switcher");
        std::fs::create_dir(&dir).unwrap();
        let old = std::fs::File::create(dir.join(".tauri.lock")).unwrap();
        fs2::FileExt::try_lock_exclusive(&old).unwrap();
        assert!(lock_previous(tmp.path()).is_err());
        drop(old);
        let guard = lock_previous(tmp.path()).unwrap();
        assert!(lock_previous(tmp.path()).is_err());
        drop(guard);
        std::fs::write(dir.join("switch.pending"), "pending").unwrap();
        assert!(lock_previous(tmp.path()).is_err());
    }

    #[test]
    fn window_contract() {
        let channels: V = serde_json::from_str(include_str!("channels.json")).unwrap();
        for op in channels.as_object().unwrap().values().filter_map(V::as_str) {
            assert!(
                ["main", "widget", "countdown"]
                    .iter()
                    .any(|w| permitted(w, op)),
                "{op}"
            );
        }
        for w in ["main", "message-foo", "widget", "countdown", "other"] {
            for op in [
                "unseal", "start", "shutdown", "bounds", "run", "http", "backup", "read", "unknown",
            ] {
                assert!(!permitted(w, op));
            }
        }
        for op in [
            "window:minimize",
            "window:toggle-maximize",
            "window:is-maximized",
            "window:hide-main",
        ] {
            assert_eq!(permitted("main", op), cfg!(windows));
            for label in ["widget", "countdown", "message-foo", "other"] {
                assert!(!permitted(label, op));
            }
        }
        for op in [
            "gravity:list",
            "gravity:threads",
            "gravity:preview",
            "gravity:create",
            "gravity:rename",
            "gravity:archive",
            "gravity:restore",
        ] {
            assert!(!permitted("main", op));
            assert!(!permitted("widget", op));
            assert!(!channels.as_object().unwrap().values().any(|v| v == op));
        }
        for w in ["main", "widget"] {
            assert!(permitted(w, "provider:select"));
            assert!(permitted(w, "updates:check"));
        }
        assert!(!permitted("countdown", "updates:check"));
        assert!(valid("updates:check", &json!([])));
        assert!(!valid("updates:check", &json!(["url"])));
        assert!(!permitted("countdown", "provider:select"));
        assert!(permitted("main", "account:login-link"));
        assert!(!permitted("widget", "account:login-link"));
        assert!(!permitted("countdown", "account:login-link"));
        assert!(valid("account:login-link", &json!([])));
        assert!(!valid("account:login-link", &json!(["other"])));
        assert!(!permitted("widget", "settings:update"));
        assert!(valid("provider:select", &json!(["gravity"])));
        assert!(valid("provider:select", &json!(["codex"])));
        assert!(!valid("provider:select", &json!(["follow"])));
        assert!(!valid("provider:select", &json!(["gravity", "codex"])));
        for mode in ["gravity", "codex", "follow"] {
            assert!(valid("settings:update", &json!([{"trayQuotaMode": mode}])));
        }
        assert!(!valid(
            "settings:update",
            &json!([{"trayQuotaMode":"other"}])
        ));
        assert!(!valid(
            "settings:update",
            &json!([{"lastProvider":"gravity"}])
        ));
        assert!(valid("gravity:open", &json!(["primary"])));
        assert!(!valid("gravity:open", &json!(["legacy-profile"])));
        assert!(!permitted("widget", "gravity:auth-login-start"));
        assert!(!permitted("widget", "gravity:auth-login-submit"));
        assert!(!permitted("widget", "gravity:auth-delete"));
        assert!(!permitted("countdown", "gravity:auth-switch"));
        assert!(!permitted("countdown", "gravity:open"));
        assert!(!permitted("widget", "account:delete"));
        assert!(!valid("account:delete", &json!(["id", true])));
        assert!(!valid(
            "account:delete",
            &json!(["id", {"active":true,"confirmation":""}])
        ));
        assert!(valid(
            "account:delete",
            &json!(["id", {"active":true,"confirmation":"确认清除"}])
        ));
        assert!(!valid(
            "account:switch",
            &json!(["id", {"restartCodex":false,"resumeTasks":true}])
        ));
        assert!(valid(
            "account:switch",
            &json!(["id", {"restartCodex":true,"resumeTasks":true}])
        ));
        {
            let op = "account:reauth";
            assert!(valid(op, &json!(["id", true])));
            assert!(valid(op, &json!(["id", false])));
            assert!(!valid(op, &json!(["id"])));
            assert!(!valid(op, &json!(["id", "true"])));
        }
        assert!(!permitted("message-foo", "account:switch"));
        assert!(!valid("settings:update", &json!([{"__proto__":{}}])));
        for value in [0, 5, 30, 300] {
            assert!(valid(
                "settings:update",
                &json!([{"autoSwitchCountdownSeconds":value}])
            ));
        }
        for value in [json!(-1), json!(301), json!(1.5), json!("0"), V::Null] {
            assert!(!valid(
                "settings:update",
                &json!([{"autoSwitchCountdownSeconds":value}])
            ));
        }
        assert!(permitted("widget", "settings:resume"));
        assert!(!permitted("countdown", "settings:resume"));
        assert!(valid("settings:resume", &json!([false])));
        assert!(!valid("settings:resume", &json!([true, true])));
        assert!(!valid("settings:resume", &json!([{"launchAtLogin":true}])));
        assert_eq!(
            valid("settings:update", &json!([{"switchOnExhaustion":true}])),
            cfg!(windows)
        );
        assert!(valid("settings:update", &json!([{"resumeOnSwitch":true}])));
        assert!(!valid("settings:update", &json!([{"resumeOnSwitch":1}])));
    }
}
