use crate::{
    data::{limited, number, string},
    engine::{Event, Sender},
    Fail, Result,
};
use serde_json::{json, Value as V};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
#[cfg(target_os = "macos")]
use wait_timeout::ChildExt;
pub const QUOTA: &str = "https://chatgpt.com/backend-api/wham/usage";
pub const RESET: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
pub const SUB: &str = "https://chatgpt.com/backend-api/subscriptions?account_id=";
pub const TOKEN: &str = "https://auth.openai.com/oauth/token";
pub const RELEASES: &str = "https://api.github.com/repos/GboyCode/CodexAuth/releases";
fn valid(url: &str, method: &str) -> bool {
    match method {
        "GET" => {
            url == QUOTA
                || url == RESET
                || url.strip_prefix(SUB).is_some_and(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                })
                || url.strip_prefix(RELEASES).is_some_and(|s| {
                    s == "/latest"
                        || s.starts_with("?per_page=")
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"?=&_".contains(&b))
                })
        }
        "POST" => url == TOKEN || url == format!("{RESET}/consume"),
        _ => false,
    }
}
fn https_client(timeout_secs: u64) -> reqwest::Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .https_only(true)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
}

// Public image only. Keep the webview offline and never accept a caller URL or headers.
pub fn feedback_qr() -> Result<V> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let response = https_client(8)
        .and_then(|client| {
            client
                .get("https://cos-mrgpc.mrgrl.com/CapySwitch.jpg")
                .send()
        })
        .map_err(|_| "二维码加载失败")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("二维码加载失败".into());
    }
    let image = limited(response, 2 * 1024 * 1024)?;
    let mime = if image.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if image.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        return Err("二维码图片格式无效".into());
    };
    Ok(V::String(format!(
        "data:{mime};base64,{}",
        STANDARD.encode(image)
    )))
}

pub fn http(a: &V) -> Result<V> {
    let (url, method) = (string(&a[0])?, string(&a[1])?);
    if !valid(url, method) {
        return Err("不支持的服务地址。".into());
    }
    let network = |e: reqwest::Error| {
        if e.is_timeout() {
            Fail::new(
                "NETWORK_TIMEOUT",
                "连接官方接口超时，请检查网络或代理设置。",
            )
        } else {
            Fail::new("NETWORK", "无法连接官方接口，请检查网络或代理设置。")
        }
    };
    let client = https_client(if url == TOKEN { 30 } else { 15 }).map_err(network)?;
    let mut req = if method == "GET" {
        client.get(url)
    } else {
        client.post(url).body(string(&a[3])?.to_owned())
    };
    for (key, val) in a[2].as_object().ok_or("无效请求。")? {
        match key.to_ascii_lowercase().as_str() {
            "content-length" => continue,
            "authorization" | "chatgpt-account-id" if !url.starts_with("https://chatgpt.com/") => {
                return Err("请求身份不匹配。".into())
            }
            "accept" | "authorization" | "chatgpt-account-id" | "content-type" | "user-agent"
            | "idempotency-key" => req = req.header(key, string(val)?),
            _ => return Err("请求格式错误。".into()),
        }
    }
    let res = req.send().map_err(network)?;
    let status = res.status().as_u16();
    let retry = res
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = limited(res, 1024 * 1024)?;
    Ok(
        json!({"status":status,"headers":{"retry-after":retry},"text":String::from_utf8_lossy(&bytes)}),
    )
}
pub fn executable(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::home_dir() {
            roots.push(home.join("Applications"))
        }
        roots.iter().any(|root| {
            ["Codex.app", "ChatGPT.app"].iter().any(|app| {
                let base = root.join(app).join("Contents/Resources");
                [
                    "codex",
                    "bin/codex",
                    "codex-cli/bin/codex",
                    "codex-cli/CodexCLI.app/Contents/MacOS/codex",
                ]
                .iter()
                .any(|p| base.join(p) == path)
            })
        })
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").is_some_and(|dir| {
            path.starts_with(PathBuf::from(dir).join("OpenAI/Codex/bin"))
                && path.ends_with("codex.exe")
                && !path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
        })
    }
}
fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stderr(Stdio::null())
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    c
}
#[cfg(target_os = "macos")]
pub fn run(a: &V) -> Result<V> {
    let exe = string(&a[0])?;
    if !matches!(
        exe,
        "/usr/bin/open" | "/usr/bin/pgrep" | "/usr/bin/pkill" | "/bin/ps"
    ) && !executable(Path::new(exe))
    {
        return Err("不支持的本机程序。".into());
    }
    let mut cmd = command(Path::new(exe));
    for arg in a[1].as_array().ok_or("无效参数。")? {
        cmd.arg(string(arg)?);
    }
    let timeout = number(&a[2])?.min(60000);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || limited(stdout, 4 * 1024 * 1024));
    let Some(status) = child.wait_timeout(Duration::from_millis(timeout))? else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("系统操作超时。".into());
    };
    if !status.success() {
        let mut e = Fail::from("系统程序未完成操作。");
        e.exit_code = status.code();
        return Err(e);
    }
    Ok(json!(String::from_utf8_lossy(
        &reader.join().map_err(|_| "读取进程响应失败。")??
    )
    .trim()))
}
pub fn stream(tx: &Sender, id: u64, event: &str, data: V) {
    let _ = tx.send(Event::Deliver(
        json!({"kind":"stream","id":id,"event":event,"data":data}),
    ));
}
#[derive(Default)]
pub struct Workers {
    children: HashMap<u64, Child>,
    watchers: HashMap<u64, notify::RecommendedWatcher>,
    #[cfg(windows)]
    pipes: HashMap<u64, tokio::sync::oneshot::Sender<Vec<u8>>>,
}
impl Workers {
    pub fn call(&mut self, op: &str, a: &V, tx: &Sender, root: &Path, home: &Path) -> Result<V> {
        let id = number(&a[0])?;
        match op {
            "rpcStart" => {
                let exe = Path::new(string(&a[1])?);
                let dir = Path::new(string(&a[2])?);
                let login = a[3] == true;
                if !executable(exe)
                    || (if login {
                        dir.parent() != Some(root.join("login-sessions").as_path())
                    } else {
                        dir != home
                    })
                {
                    return Err("无效的官方登录程序或目录。".into());
                }
                let mut cmd = command(exe);
                if login {
                    for (k, _) in std::env::vars_os() {
                        if ["CODEX_", "CHATGPT_", "OPENAI_"]
                            .iter()
                            .any(|prefix| k.to_string_lossy().to_uppercase().starts_with(prefix))
                        {
                            cmd.env_remove(k);
                        }
                    }
                    cmd.args(["-c", "cli_auth_credentials_store=\"file\""]);
                }
                let mut child = cmd
                    .current_dir(dir)
                    .env("CODEX_HOME", dir)
                    .args(["app-server", "--listen", "stdio://"])
                    .stdin(Stdio::piped())
                    .spawn()?;
                let stdout = child.stdout.take().unwrap();
                self.children.insert(id, child);
                let tx = tx.clone();
                thread::spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    loop {
                        let mut line = String::new();
                        if !matches!(
                            reader.by_ref().take(1048577).read_line(&mut line),
                            Ok(1..=1048576)
                        ) {
                            break;
                        }
                        if tx.send(Event::Deliver(json!({"kind":"stream","id":id,"event":"line","data":line.trim_end()}))).is_err(){break}
                    }
                    let _ = tx.send(Event::ChildEnded(id));
                });
            }
            "rpcWrite" => {
                let line = string(&a[1])?;
                let msg: V = serde_json::from_str(line)?;
                if !matches!(
                    msg["method"].as_str(),
                    Some(
                        "initialize"
                            | "initialized"
                            | "account/login/start"
                            | "thread/goal/get"
                            | "thread/goal/set"
                    )
                ) {
                    return Err("不支持的客户端请求。".into());
                }
                let pipe = self
                    .children
                    .get_mut(&id)
                    .and_then(|c| c.stdin.as_mut())
                    .ok_or("登录程序已关闭。")?;
                pipe.write_all(line.as_bytes())?;
                pipe.flush()?;
            }
            "rpcEnd" => {
                if let Some(c) = self.children.get_mut(&id) {
                    c.stdin.take();
                }
            }
            "rpcStop" => {
                if let Some(c) = self.children.get_mut(&id) {
                    let _ = c.kill();
                }
            }
            "watch" => {
                use notify::{event::ModifyKind, EventKind, RecursiveMode, Watcher};
                let dir = PathBuf::from(string(&a[1])?);
                let base = dir.clone();
                let canonical = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                let tx = tx.clone();
                let mut watcher =
                    notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
                        let Ok(e) = e else {
                            return stream(&tx, id, "error", V::Null);
                        };
                        let kind = match e.kind {
                            EventKind::Access(_) => return,
                            EventKind::Modify(ModifyKind::Name(_)) => "rename",
                            EventKind::Modify(_) => "change",
                            _ => "rename",
                        };
                        for p in e.paths {
                            if let Ok(name) = p
                                .strip_prefix(&base)
                                .or_else(|_| p.strip_prefix(&canonical))
                            {
                                stream(&tx, id, kind, json!(name));
                            }
                        }
                    })
                    .map_err(|_| "文件监听不可用。")?;
                watcher
                    .watch(
                        &dir,
                        if a[2] == true {
                            RecursiveMode::Recursive
                        } else {
                            RecursiveMode::NonRecursive
                        },
                    )
                    .map_err(|_| "目录不可用。")?;
                self.watchers.insert(id, watcher);
            }
            "unwatch" => {
                self.watchers.remove(&id);
            }
            #[cfg(windows)]
            "pipeStart" | "pipeWrite" | "pipeClose" => self.pipe(op, id, &a[1], tx)?,
            #[cfg(target_os = "macos")]
            "terminateDesktop" => {
                let pid = i32::try_from(id).map_err(|_| "无效进程")?;
                if pid <= 1 || a[1] != "SIGTERM" {
                    return Err("无效进程".into());
                }
                let result = Command::new("/bin/ps")
                    .args(["-p", &pid.to_string(), "-o", "comm="])
                    .output()?;
                let path = String::from_utf8_lossy(&result.stdout);
                if !["Codex", "ChatGPT"].iter().any(|n| {
                    path.trim()
                        .ends_with(&format!("/{n}.app/Contents/MacOS/{n}"))
                }) {
                    return Err("桌面进程已变化。".into());
                }
                // The desktop PID and its executable have both been checked.
                if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                    return Err("桌面进程无法退出。".into());
                }
            }
            _ => return Err("无效服务请求。".into()),
        }
        Ok(V::Null)
    }
    pub fn reap(&mut self, id: u64) {
        if let Some(mut c) = self.children.remove(&id) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
impl Drop for Workers {
    fn drop(&mut self) {
        for c in self.children.values_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
#[cfg(windows)]
impl Workers {
    fn pipe(&mut self, op: &str, id: u64, arg: &V, tx: &Sender) -> Result<()> {
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        match op {
            "pipeStart" => {
                let p = string(arg)?.to_owned();
                let suffix = p
                    .strip_prefix(r"\\.\pipe\codex-app-tools-")
                    .or_else(|| p.strip_prefix(r"\\.\pipe\codex-browser-use-"))
                    .ok_or("无效管道")?;
                uuid::Uuid::parse_str(suffix).map_err(|_| "无效管道")?;
                let (send, recv) = tokio::sync::oneshot::channel::<Vec<u8>>();
                self.pipes.insert(id, send);
                let tx = tx.clone();
                tauri::async_runtime::spawn(async move {
                    let exchange = async {
                        let mut pipe = tokio::net::windows::named_pipe::ClientOptions::new()
                            .open(&p)
                            .ok()?;
                        stream(&tx, id, "connect", V::Null);
                        pipe.write_all(&recv.await.ok()?).await.ok()?;
                        let len = pipe.read_u32_le().await.ok()?;
                        if len > 8 * 1024 * 1024 {
                            return None;
                        }
                        let mut buf = vec![0; len as usize + 4];
                        buf[..4].copy_from_slice(&len.to_le_bytes());
                        pipe.read_exact(&mut buf[4..]).await.ok()?;
                        Some(buf)
                    };
                    match tokio::time::timeout(Duration::from_secs(16), exchange).await {
                        Ok(Some(b)) => stream(&tx, id, "data", json!(B64.encode(b))),
                        _ => stream(&tx, id, "error", json!({"code":"EPIPE"})),
                    }
                });
            }
            "pipeWrite" => self
                .pipes
                .remove(&id)
                .ok_or("连接已关闭")?
                .send(B64.decode(string(arg)?).map_err(|_| "数据无效")?)
                .map_err(|_| "发送失败")?,
            _ => {
                self.pipes.remove(&id);
            }
        }
        Ok(())
    }
}
