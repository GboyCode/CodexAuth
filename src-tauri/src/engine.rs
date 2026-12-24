// All modifications of the account index and auth files run on this single owner.
use crate::{
    auth::*, crypto::Vault, desktop, login::Login, portable::Selection, recovery::Recovery,
    schedule::Schedule, services::Workers, store::Store, updates, Fail, Result,
};
use serde_json::{json, Value as V};
use std::{path::PathBuf, sync::mpsc, thread, time::Duration};
use tauri::AppHandle;
use tokio::sync::oneshot;

pub type Sender = mpsc::Sender<Event>;
pub type Answer = oneshot::Sender<std::result::Result<V, String>>;
pub enum Event {
    Call(String, V, Option<Answer>),
    Deliver(V),
    ChildEnded(u64),
    Stop,
    Update(Result<V>, bool, Option<Answer>),
    Gravity(Box<crate::antigravity::GravityEvent>),
}
#[derive(Clone)]
pub struct Engine(pub Sender, Arc<AtomicU64>);
impl Engine {
    pub fn start(app: Option<AppHandle>, profile: Profile) -> Self {
        let (tx, rx) = mpsc::channel();
        let owner = tx.clone();
        let revision = Arc::new(AtomicU64::new(0));
        let signal = revision.clone();
        thread::Builder::new()
            .name("capyswitch-native".into())
            .stack_size(10 * 1024 * 1024)
            .spawn(move || {
                if run(app, profile, owner, rx, signal).is_err() {
                    eprintln!("CapySwitch native worker stopped");
                }
            })
            .expect("worker thread unavailable");
        Self(tx, revision)
    }
    pub fn request(&self, op: &str, args: V) -> oneshot::Receiver<std::result::Result<V, String>> {
        if matches!(
            op,
            "shutdown"
                | "account:delete"
                | "account:switch"
                | "account:login-start"
                | "account:reauth"
                | "account:import-current"
                | "account:import-portable"
                | "account:import-codexauth"
                | "codex:restart"
                | "recovery-countdown:cancel"
        ) || (op == "settings:update"
            && [
                "autoSwitchOnLimit",
                "switchOnExhaustion",
                "autoResetOnWeeklyLimit",
                "restartAfterSwitch",
            ]
            .iter()
            .any(|key| args[0].get(*key).is_some()))
        {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
        let (tx, rx) = oneshot::channel();
        let _ = self.0.send(Event::Call(op.into(), args, Some(tx)));
        rx
    }
    pub async fn call(&self, op: &str, args: V) -> std::result::Result<V, String> {
        self.request(op, args)
            .await
            .map_err(|_| "后台服务已退出。")?
    }
    pub fn send(&self, op: &str, args: V) {
        drop(self.request(op, args));
    }
}
pub struct Profile {
    pub app_data: PathBuf,
    pub home: PathBuf,
    pub isolated: bool,
    pub verify: bool,
    pub vault: Option<Vault>,
}
impl Profile {
    pub fn root(&self) -> PathBuf {
        self.app_data.join("coding-auth")
    }
}
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
pub struct Core {
    pub signal: Arc<AtomicU64>,
    pub app: Option<AppHandle>,
    pub store: Store,
    pub workers: Workers,
    pub tx: Sender,
    pub login: Login,
    pub selection: Option<Selection>,
    pub schedule: Schedule,
    pub recovery: Recovery,
    #[cfg(target_os = "macos")]
    pub client: Option<String>,
    pub gravity_flow: crate::antigravity::AuthFlow,
    pub gravity_cli: Option<crate::antigravity::cli::CliInfo>,
    pub gravity_plans: crate::antigravity::tier::PlanQueue,
    pub gravity_usage_job: Option<crate::antigravity::UsageJob>,
    pub gravity_auto: crate::antigravity::GravityAuto,
    pub client_version: V,
    pub cache: Option<(String, i64, V)>,
    pub update_pending: bool,
    pub pending: Option<(String, String, Auth)>,
}
impl Core {
    pub fn new(
        app: Option<AppHandle>,
        profile: Profile,
        tx: Sender,
        signal: Arc<AtomicU64>,
    ) -> Self {
        let mut login = Login::default();
        login.id = 100;
        login.status = json!({"state":"idle"});
        Self {
            app,
            tx,
            signal,
            store: Store::new(profile),
            workers: Workers::default(),
            login,
            selection: None,
            schedule: Schedule::new(),
            recovery: Recovery::default(),
            client_version: V::Null,
            cache: None,
            update_pending: false,
            pending: None,
            #[cfg(target_os = "macos")]
            client: None,
            gravity_flow: crate::antigravity::AuthFlow::default(),
            gravity_cli: None,
            gravity_plans: Default::default(),
            gravity_usage_job: None,
            gravity_auto: crate::antigravity::GravityAuto::new(),
        }
    }
    pub fn tr<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.store.setting("language") == "en" {
            en
        } else {
            zh
        }
    }
    pub fn worker(&mut self, op: &str, a: V) -> Result<V> {
        if self.store.profile.isolated {
            return Err("隔离环境禁止操作客户端。".into());
        }
        self.workers
            .call(op, &a, &self.tx, &self.store.root, &self.store.home)
    }
    pub fn ui(&self, op: &str, a: V) -> Result<V> {
        #[cfg(all(test, windows))]
        if op == "visible" && a[0] == "countdown" && self.recovery.desktop.is_some() {
            return Ok(json!(true));
        }
        match &self.app {
            Some(app) => desktop::foreground(app, op, &a),
            None => Ok(V::Null),
        }
    }
    pub fn dialog(&self, op: &str, a: V) -> Result<V> {
        if self.store.profile.isolated {
            return Err("隔离环境禁止外部操作。".into());
        }
        desktop::background(
            self.app.as_ref().ok_or("窗口不可用。")?,
            op,
            &a,
            &self.store.home,
            &self.store.root,
        )
    }
    pub fn confirm(&self, message: &str, detail: &str, action: &str) -> Result<bool> {
        #[cfg(all(test, windows))]
        if let Some(desktop) = &self.recovery.desktop {
            return Ok(desktop.confirmations.get());
        }
        Ok(self.dialog("message",json!([{"language":self.store.setting("language"),"title":"CapySwitch","message":message,"detail":detail,"buttons":[self.tr("取消","Cancel"),action],"primaryId":1,"cancelId":0,"defaultId":0}]))?["response"]==1)
    }
    fn start(&mut self, quiet: bool) -> Result<V> {
        self.store.open()?;
        if self.store.profile.verify {
            return Ok(json!({"count":self.store.rows().len()}));
        }
        self.recover_switch(true)?;
        // Loading the manager must not rewrite the shared Codex client's configuration.
        // Explicit account changes configure file storage in switching.rs.
        self.store.maintenance()?;
        if !self.store.profile.isolated {
            #[cfg(windows)]
            {
                self.apply_setup_language()?;
                self.client_version = json!(crate::win_client::version());
            }
            self.load_recovery()?;
            let _ = self.worker("watch", json!([1, self.store.home, false]));
            #[cfg(windows)]
            {
                let _ = self.worker("watch", json!([2, self.store.home.join("sessions"), true]));
            }
            // A broken optional provider must not lock users out of Codex.
            let _ = self.recover_gravity_selection(!quiet);
            self.start_gravity_watchers();
        }
        self.menu()?;
        Ok(json!({"settings":self.settings()}))
    }
    fn command(&mut self, op: &str, a: V) -> Result<V> {
        let id = text(&a[0]);
        if op == "start" {
            return self.start(a[0] == true);
        }
        if self.store.profile.verify {
            return Err("只读核验禁止其他操作。".into());
        }
        match op {
            "shutdown" => {
                self.flush()?;
                if self.login.busy() {
                    self.end_login("cancelled", "已取消登录。")
                }
                let _ = self.cancel_gravity_countdown(false);
                self.stop_gravity_workers();
                return Ok(V::Null);
            }
            "gravity:auth-state"
            | "gravity:auth-retry"
            | "gravity:auth-save-current"
            | "gravity:auth-login-start"
            | "gravity:auth-login-submit"
            | "gravity:auth-login-cancel"
            | "gravity:auth-login-open"
            | "gravity:auth-switch"
            | "gravity:auth-rename"
            | "gravity:auth-delete"
            | "gravity:restart" => return self.gravity_auth(op, &a),
            "gravity:open" => return self.open_gravity_primary(id),
            "state:get" => return Ok(self.state(a[0] == true)),
            "dashboard:all-accounts" => {
                // Fold newer local Codex usage into the same snapshot as the grid.
                let _ = self.quota(false);
                return Ok(self.dashboard());
            }
            "quota:get" if a[0]["online"] == true => return self.refresh_current_quota(),
            "quota:get" => return self.quota(a[0]["force"] == true),
            "quota:refresh-stale" => return self.stale(),
            "account:check-quota" => return self.check(id, crate::online::Query::Manual),
            "refreshMenu" => {
                self.menu()?;
                return Ok(V::Null);
            }
            "account:login-start" => return self.begin_login(id, None, a[1] == true),
            "account:login-link" => return self.login.link(),
            "account:login-open" => return self.reopen(),
            "account:login-cancel" => {
                self.end_login("cancelled", "已取消登录。");
                return Ok(self.login.status.clone());
            }
            "account:select-portable" => return self.select_files(),
            "account:cancel-portable" => {
                if self.selection.as_ref().is_some_and(|s| s.id == id) {
                    self.selection = None
                }
                return Ok(V::Null);
            }
            "account:export-portable" => return self.export(id, text(&a[1])),
            "account:import-portable" => {
                self.flush()?;
                return self.import_files(id, text(&a[1]));
            }
            "account:import-codexauth" => {
                self.flush()?;
                return self.import_codexauth();
            }
            "account:import-current" => {
                self.flush()?;
                self.store.sync(Some(id))?;
            }
            "account:delete" => {
                let result = self.purge_account(id, &a[1]);
                self.changed();
                let mut snapshot = self.state(false);
                snapshot["purgeResult"] = result?;
                return Ok(snapshot);
            }
            "account:switch" | "account:reauth" | "codex:restart" => {
                self.flush()?;
                self.invalidate()?;
                match op {
                    "account:switch" => {
                        let switched = if a[1]["resumeTasks"] == true {
                            self.switch_and_resume(id)?
                        } else {
                            self.switch(id, a[1]["restartCodex"] == true, false)?
                        };
                        if !switched {
                            return Ok(json!({"canceled":true}));
                        }
                        return Ok(self.state(false));
                    }
                    "codex:restart" => {
                        self.stop_client(false)?;
                        return self.start_client();
                    }
                    _ => self.reauth(id, a[1] == true)?,
                }
            }
            "account:update" => {
                let i = self.store.pos(id)?;
                let name = text(&a[1]["displayName"]).trim();
                if !name.is_empty() {
                    self.store.edit(|idx| {
                        idx["accounts"][i]["displayName"] = json!(name);
                        idx["accounts"][i]["updatedAt"] = now();
                        Ok(())
                    })?
                }
            }
            "account:reorder" => self.reorder(&a[0])?,
            "provider:select" => {
                if !matches!(id, "codex" | "gravity") {
                    return Err("参数格式错误。".into());
                }
                if self.store.setting("lastProvider") != id {
                    self.update_settings(json!({"lastProvider":id}))?;
                    self.menu()?;
                    self.ui(
                        "emit",
                        json!(["*","state:changed",{"scope":"provider","provider":id}]),
                    )?;
                }
                return Ok(V::Null);
            }
            "settings:update" => self.update_settings(a[0].clone())?,
            "settings:resume" => {
                self.update_settings(json!({"resumeOnSwitch":a[0].as_bool().ok_or("无效设置")?}))?
            }
            "bounds" => {
                self.update_settings(a[0].clone())?;
                self.menu()?;
                return Ok(V::Null);
            }
            "recovery-countdown:ready" => {
                if self.gravity_auto.counting() {
                    return self.ready_gravity_countdown();
                }
                return self.ready_countdown();
            }
            "recovery-countdown:cancel" | "countdownClosed" => {
                if self.gravity_auto.counting() {
                    return self.cancel_gravity_countdown(true);
                }
                return self.cancel_countdown();
            }
            _ => return Err("操作不可用。".into()),
        }
        self.changed();
        Ok(self.state(false))
    }
    fn stream(&mut self, msg: V) {
        let id = msg["id"].as_u64().unwrap_or(0);
        if id == 1 || id == 2 {
            let name = text(&msg["data"]);
            if name == "auth.json" {
                self.schedule.sync = ms() + 450
            }
            if id == 2 || name.starts_with("logs_") {
                self.schedule.logs = ms() + 1000;
            }
        } else {
            if id == crate::antigravity::auto::WATCH_ROOT_ID
                || id == crate::antigravity::auto::WATCH_CONVERSATIONS_ID
            {
                if msg["event"] == "error" {
                    self.on_gravity_watch_error(id);
                } else if crate::antigravity::auto::is_activity_path(id, text(&msg["data"])) {
                    self.on_gravity_activity();
                }
                return;
            }
            if self.login.busy() && self.login.id == id && msg["event"] == "line" {
                if let Err(e) = self.login_line(text(&msg["data"])) {
                    self.end_login("error", &e.message)
                }
            }
        }
    }
    pub fn update(&mut self, automatic: bool, reply: Option<Answer>) {
        if self.update_pending || self.store.profile.isolated || self.store.profile.verify {
            answer(reply, Ok(json!({"ok":false,"busy":true})));
            return;
        }
        self.update_pending = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Update(updates::check(), automatic, reply));
        });
    }
    fn present_update(&self, res: Result<V>, auto: bool) -> Result<V> {
        let ok = res.is_ok();
        let data = res.unwrap_or_else(|_| json!({"ok":false}));
        let newer = data["comparison"] == 1;
        if auto
            && (!newer
                || !["main", "widget"]
                    .iter()
                    .any(|label| self.ui("visible", json!([label])).is_ok_and(|v| v == true)))
        {
            return Ok(data);
        }
        let msg = if newer {
            format!(
                "{} v{}",
                self.tr("发现新版本", "New version"),
                text(&data["latestVersion"])
            )
        } else if ok {
            self.tr("已是最新版本", "Up to date").into()
        } else {
            self.tr("暂时无法检查更新", "Update check failed").into()
        };
        let buttons = if newer {
            json!([
                self.tr("下载更新", "Download"),
                self.tr("更新说明", "Release notes"),
                self.tr("稍后", "Later")
            ])
        } else {
            json!([self.tr("知道了", "OK")])
        };
        let response=self.dialog("message",json!([{"title":"CapySwitch","language":self.store.setting("language"),"message":msg,"detail":format!("v{}",crate::state::VERSION),"buttons":buttons,"cancelId":if newer{2}else{0},"defaultId":if auto{2}else{0},"primaryId":0}]))?;
        if newer && matches!(response["response"].as_u64(), Some(0 | 1)) {
            self.dialog(
                "open",
                json!([data[if response["response"] == 0 {
                    "url"
                } else {
                    "release"
                }]]),
            )?;
        }
        Ok(data)
    }
}
pub fn answer(tx: Option<Answer>, result: Result<V>) {
    if let Some(tx) = tx {
        let _ = tx.send(result.map_err(|e: Fail| e.message));
    }
}
fn run(
    app: Option<AppHandle>,
    profile: Profile,
    tx: Sender,
    rx: mpsc::Receiver<Event>,
    signal: Arc<AtomicU64>,
) -> Result<()> {
    let mut core = Core::new(app, profile, tx, signal);
    let mut active = false;
    let mut last = std::time::Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(if active { 500 } else { 60000 })) {
            Ok(Event::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Event::Call(op, a, reply)) => {
                if op == "updates:check" && active {
                    core.update(false, reply)
                } else if op == "gravity:auth-usage" && active && !core.store.profile.verify {
                    core.gravity_usage_async(&a, reply);
                } else {
                    let result = if !active && op != "start" && op != "shutdown" {
                        Err("应用尚未就绪。".into())
                    } else {
                        core.command(&op, a)
                    };
                    if op == "start" {
                        active = result.is_ok() && !core.store.profile.verify
                    }
                    if op == "shutdown" && result.is_ok() {
                        active = false
                    }
                    answer(reply, result)
                }
            }
            Ok(Event::Update(result, auto, reply)) => {
                core.update_pending = false;
                answer(reply, core.present_update(result, auto))
            }
            Ok(Event::Deliver(msg)) => core.stream(msg),
            Ok(Event::Gravity(ev)) => core.on_gravity_event(*ev),
            Ok(Event::ChildEnded(id)) => {
                core.workers.reap(id);
                if core.login.id == id && core.login.busy() {
                    core.end_login("error", "登录程序已关闭，请重试。")
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if active && !core.store.profile.isolated && last.elapsed() >= Duration::from_millis(450) {
            let elapsed = last.elapsed();
            last = std::time::Instant::now();
            core.tick(elapsed.as_millis() as i64)
        }
    }
    core.stop_gravity_workers();
    Ok(())
}
