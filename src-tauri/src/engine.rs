// One private QuickJS context for the shared policies. It owns the account
// queue. The webview has no reference to this context or to its native API.
use crate::{
    crypto::{self, Vault},
    data::{self, number, string, Data},
    desktop,
    services::{self, Workers},
    Fail, Result,
};
use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde_json::{json, Value as V};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tauri::AppHandle;
use tokio::sync::oneshot;

pub type Sender = mpsc::Sender<Event>;
type Answer = oneshot::Sender<std::result::Result<V, String>>;
pub enum Event {
    Call(String, V, Option<Answer>),
    Deliver(V),
    ChildEnded(u64),
    Stop,
}
#[derive(Clone)]
pub struct Engine(pub Sender);
impl Engine {
    pub fn start(app: Option<AppHandle>, profile: Profile) -> Self {
        let (tx, rx) = mpsc::channel();
        let owner = tx.clone();
        thread::Builder::new()
            .name("codexauth-policy".into())
            .stack_size(10 * 1024 * 1024)
            .spawn(move || {
                if run(app, profile, owner, rx).is_err() {
                    eprintln!("CodexAuth policy worker stopped");
                }
            })
            .expect("worker thread unavailable");
        Self(tx)
    }
    pub fn request(&self, op: &str, args: V) -> oneshot::Receiver<std::result::Result<V, String>> {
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
        let _ = self.0.send(Event::Call(op.into(), args, None));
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
        self.app_data.join("codex-auth-switcher")
    }
    fn environment(&self) -> V {
        #[cfg(target_os = "macos")]
        let uid = unsafe { libc::getuid() };
        #[cfg(windows)]
        let uid = 0;
        json!({"home":std::env::home_dir(),"appData":self.app_data,"uid":uid,
      "platform":if cfg!(windows){"win32"}else{"darwin"},
      "smoke":std::env::args_os().any(|arg|arg=="--smoke-test"),"version":env!("CARGO_PKG_VERSION"),"arch":if cfg!(target_arch="aarch64"){"arm64"}else{"x64"},
      "isolated":self.isolated,"verifyOnly":self.verify,"packaged":!self.isolated,
      "env":{"CODEX_HOME":self.home,"LOCALAPPDATA":std::env::var_os("LOCALAPPDATA"),
        "CODEX_APP_TOOLS_PIPE_PATH":std::env::var_os("CODEX_APP_TOOLS_PIPE_PATH")}})
    }
}
struct Host {
    app: Option<AppHandle>,
    profile: Profile,
    tx: Sender,
    waiting: HashMap<u64, Answer>,
    data: Data,
    workers: Workers,
}
fn response(result: Result<V>) -> V {
    match result {
        Ok(v) => json!({"value":v}),
        Err(e) => json!({"error":e}),
    }
}
impl Host {
    fn call(&mut self, op: &str, a: V, id: u64) -> Result<V> {
        if self.profile.verify
            && !matches!(
                op,
                "environment"
                    | "read"
                    | "stat"
                    | "list"
                    | "join"
                    | "parent"
                    | "name"
                    | "resolve"
                    | "reply"
                    | "unseal"
                    | "sha256"
                    | "backup"
            )
        {
            return Err("只读模式不能修改本地数据。".into());
        }
        let root = self.profile.root();
        let isolated = self.profile.isolated;
        if id > 0 {
            #[cfg(test)]
            if isolated && ((op == "run" && a[0] == "/usr/bin/pgrep") || op == "powershell") {
                // Only model an idle desktop. Do not execute system commands from tests.
                let res = if op == "run" {
                    Err(Fail {
                        message: "no process".into(),
                        code: "EXIT",
                        exit_code: Some(1),
                    })
                } else {
                    Ok(json!("[]"))
                };
                let _ = self.tx.send(Event::Deliver(
                    json!({"kind":"result","id":id,"data":response(res)}),
                ));
                return Ok(V::Null);
            }
            if isolated && !matches!(op, "portable" | "rollout") {
                return Err("隔离环境禁止外部操作。".into());
            }
            let tx = self.tx.clone();
            let app = self.app.clone();
            let home = self.profile.home.clone();
            let op = op.to_owned();
            thread::spawn(move || {
                let res = (|| match op.as_str() {
                    "http" => services::http(&a),
                    "portable" => crypto::portable(a[0] == true, &a[1], string(&a[2])?),
                    "run" | "powershell" => services::run(&op, &a),
                    "rollout" => data::rollout(std::path::Path::new(string(&a[0])?)),
                    _ => desktop::background(
                        app.as_ref().ok_or("窗口不可用")?,
                        &op,
                        &a,
                        &home,
                        &root,
                    ),
                })();
                let _ = tx.send(Event::Deliver(
                    json!({"kind":"result","id":id,"data":response(res)}),
                ));
            });
            return Ok(V::Null);
        }
        match op {
            "environment" => Ok(self.profile.environment()),
            "reply" => {
                if let Some(sender) = self.waiting.remove(&number(&a[0])?) {
                    let result = match a[1]["error"].as_str() {
                        Some(e) => Err(e.to_owned()),
                        None => Ok(a[1]["value"].clone()),
                    };
                    let _ = sender.send(result);
                }
                Ok(V::Null)
            }
            "backup" => {
                if !self.profile.verify {
                    data::backup(&root)?
                }
                Ok(V::Null)
            }
            "seal" | "unseal" => {
                if self.profile.vault.is_none() {
                    if isolated && cfg!(target_os = "macos") {
                        return Err("缺少测试密钥。".into());
                    }
                    let existing = op == "unseal"
                        || root.join("switch.pending").try_exists()?
                        || has_blobs(&root.join("accounts"))?
                        || has_blobs(&root.join("backups"))?
                        || has_blobs(&root.join("before-tauri-v1/accounts"))?;
                    self.profile.vault = Some(Vault::open(existing)?);
                }
                let vault = self.profile.vault.as_ref().unwrap();
                let text = string(&a[0])?;
                Ok(json!(if op == "seal" {
                    vault.protect(text)?
                } else {
                    vault.unprotect(text)?
                }))
            }
            "rpcStart" | "rpcWrite" | "rpcEnd" | "rpcStop" | "terminateDesktop" | "pipeStart"
            | "pipeWrite" | "pipeClose" | "watch" | "unwatch" => {
                if isolated && !matches!(op, "watch" | "unwatch") {
                    return Err("隔离环境禁止客户端操作。".into());
                }
                self.workers
                    .call(op, &a, &self.tx, &root, &self.profile.home)
            }
            "tray" | "visible" | "autostart" | "emit" | "show" | "destroy" | "countdown" => {
                if isolated && op == "autostart" {
                    return Ok(json!({"openAtLogin":false}));
                }
                match &self.app {
                    Some(app) => desktop::foreground(app, op, &a),
                    None => Ok(V::Null),
                }
            }
            _ => self.data.call(op, &a),
        }
    }
}
fn has_blobs(dir: &std::path::Path) -> Result<bool> {
    if !dir.try_exists()? {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        if entry?
            .path()
            .extension()
            .is_some_and(|s| s == "keychain" || s == "dpapi")
        {
            return Ok(true);
        }
    }
    Ok(false)
}
fn run(
    app: Option<AppHandle>,
    profile: Profile,
    tx: Sender,
    rx: mpsc::Receiver<Event>,
) -> Result<()> {
    let rt = Runtime::new().map_err(|_| "初始化失败。")?;
    rt.set_max_stack_size(5 * 1024 * 1024);
    rt.set_memory_limit(512 * 1024 * 1024);
    let ctx = Context::full(&rt).map_err(|_| "初始化失败。")?;
    let state = Rc::new(RefCell::new(Host {
        app,
        profile,
        tx,
        waiting: HashMap::new(),
        data: Data::default(),
        workers: Workers::default(),
    }));
    let host = state.clone();
    ctx.with(|ctx| -> rquickjs::Result<()> {
        ctx.globals().set(
            "__host",
            Function::new(ctx.clone(), move |op: String, raw: String, id: u64| {
                let result = serde_json::from_str(&raw)
                    .map_err(Fail::from)
                    .and_then(|args| host.borrow_mut().call(&op, args, id));
                response(result).to_string()
            })?,
        )?;
        ctx.eval::<(), _>(include_str!(concat!(env!("OUT_DIR"), "/policy.js")))
            .catch(&ctx)
            .map_err(|e| {
                #[cfg(debug_assertions)]
                eprintln!("policy init: {e}");
                let _ = e;
                rquickjs::Error::Exception
            })
    })
    .map_err(|_| "初始化失败。")?;
    let mut serial = 0;
    let mut delay = 1;
    loop {
        let now = Instant::now();
        let event = rx.recv_timeout(Duration::from_millis(delay));
        let msg = match event {
            Ok(Event::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Event::ChildEnded(id)) => {
                state.borrow_mut().workers.reap(id);
                Some(json!({"kind":"stream","id":id,"event":"exit"}))
            }
            Ok(Event::Call(op, args, reply)) => {
                serial += 1;
                if let Some(reply) = reply {
                    state.borrow_mut().waiting.insert(serial, reply);
                }
                Some(json!({"kind":"call","op":op,"args":args,"id":serial}))
            }
            Ok(Event::Deliver(v)) => Some(v),
            Err(_) => None,
        };
        ctx.with(|ctx| -> rquickjs::Result<()> {
            let receive: Function = ctx.globals().get("receive")?;
            if let Some(raw) = msg {
                receive.call::<_, ()>((raw.to_string(),))?
            }
            if now.elapsed() > Duration::from_millis(delay + 10000) {
                receive.call::<_, ()>((r#"{"kind":"call","op":"wake","args":[],"id":0}"#,))?;
            }
            ctx.globals()
                .get::<_, Function>("tick")?
                .call::<_, ()>(())?;
            Ok(())
        })
        .map_err(|_| "后台事件异常。")?;
        while rt.is_job_pending() {
            rt.execute_pending_job().map_err(|_| "后台操作失败。")?;
        }
        delay = ctx
            .with(|ctx| {
                ctx.globals()
                    .get::<_, Function>("delay")?
                    .call::<_, u64>(())
            })
            .map_err(|_| "定时器异常。")?;
    }
    Ok(())
}
