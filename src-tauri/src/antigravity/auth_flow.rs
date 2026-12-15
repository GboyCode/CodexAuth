//! Asynchronous `agy acp --login` paste-code sign-in manager and main-window restart helper.
#[cfg(windows)]
use super::Space;
use super::{
    cli::{self, CliInfo},
    cred::{self, NativeCredential},
    vault::UsageSnapshot,
};
use crate::{
    auth::ms,
    engine::{Event, Sender},
    Result,
};
#[cfg(windows)]
use cogravity_core as co;
use serde_json::{json, Value as V};
#[cfg(windows)]
use std::{collections::HashSet, os::windows::process::CommandExt};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
#[cfg(windows)]
use windows::{
    core::{Owned, PWSTR},
    Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    },
};
use zeroize::Zeroizing;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FLOW_TIMEOUT_MS: i64 = 300_000;

pub struct CompletedLogin {
    pub credential: NativeCredential,
    pub usage: Option<UsageSnapshot>,
    pub previous: Option<Zeroizing<String>>,
}

pub enum GravityEvent {
    LoginUrl {
        flow_id: u64,
        url: String,
    },
    LoginCompleted {
        flow_id: u64,
        result: std::result::Result<Box<CompletedLogin>, String>,
    },
    UsageReady,
}

struct ActiveChild {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    cancelled: AtomicBool,
}

impl ActiveChild {
    fn kill(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() {
            *stdin = None;
        }
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                cli::kill_process_tree(child.id());
                let _ = child.kill();
            }
        }
    }
}

pub struct AuthFlow {
    pub flow_id: u64,
    pub state: String,
    pub url: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub label: Option<String>,
    pub target_id: Option<String>,
    pub saved_email: Option<String>,
    pub kept_current: bool,
    pub deadline: i64,
    answered: bool,
    active: Option<Arc<ActiveChild>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Default for AuthFlow {
    fn default() -> Self {
        Self {
            flow_id: 0,
            state: "idle".to_owned(),
            url: None,
            message: None,
            error: None,
            label: None,
            target_id: None,
            saved_email: None,
            kept_current: false,
            deadline: 0,
            answered: false,
            active: None,
            worker: None,
        }
    }
}

impl AuthFlow {
    pub fn busy(&self) -> bool {
        matches!(self.state.as_str(), "starting" | "waiting" | "verifying")
    }

    pub fn view(&self) -> V {
        json!({
            "flowId": self.flow_id,
            "state": self.state,
            "url": self.url,
            "message": self.message,
            "error": self.error,
            "label": self.label,
            "targetId": self.target_id,
            "savedEmail": self.saved_email,
            "keptCurrent": self.kept_current,
            "canCancel": self.busy(),
            "canOpen": self.url.is_some() && self.state == "waiting",
        })
    }

    pub fn start(
        &mut self,
        cli_info: CliInfo,
        root: PathBuf,
        label: Option<String>,
        target_id: Option<String>,
        previous: Option<Zeroizing<String>>,
        tx: Sender,
    ) -> Result<V> {
        if self.busy() {
            return Err("已有正在进行的 Antigravity 登录流程。".into());
        }
        if !cli_info.installed {
            return Err("尚未安装官方 Antigravity CLI (agy)，请先安装。".into());
        }
        let exe = cli_info
            .path
            .as_deref()
            .map(PathBuf::from)
            .ok_or("未找到 Antigravity CLI 路径。")?;

        // agy writes only to an isolated profile. Cancel, timeout and a
        // mismatched reauthorization can never replace the user's live login.
        let sandbox = cli::isolated_home(&root)?;
        let mut cmd = Command::new(&exe);
        cmd.current_dir(sandbox.path())
            .envs(cli::isolated_home_env(sandbox.path()));
        cmd.args(["acp", "--login"])
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .env_remove("AGY_ADC_AUTH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .map_err(|_| "无法启动 Antigravity CLI 登录流程，请检查安装。")?;
        let stdin = child.stdin.take().ok_or("无法连接登录输入通道。")?;
        let stdout = child.stdout.take().ok_or("无法读取登录输出。")?;
        let stderr = child.stderr.take().ok_or("无法读取登录错误输出。")?;

        let flow_id = self.flow_id + 1;
        let handle = Arc::new(ActiveChild {
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            cancelled: AtomicBool::new(false),
        });

        *self = Self {
            flow_id,
            state: "starting".to_owned(),
            url: None,
            message: Some("正在启动官方登录流程…".to_owned()),
            error: None,
            label,
            target_id,
            saved_email: None,
            kept_current: false,
            deadline: ms() + FLOW_TIMEOUT_MS,
            answered: false,
            active: Some(handle.clone()),
            worker: None,
        };

        let tail = Arc::new(Mutex::new(String::new()));
        let spawn_reader = |reader: Box<dyn std::io::Read + Send>,
                            tx_line: Sender,
                            tail_buf: Arc<Mutex<String>>| {
            thread::spawn(move || {
                let mut buf = BufReader::new(reader);
                let mut line = String::new();
                while let Ok(n) = buf.read_line(&mut line) {
                    if n == 0 {
                        break;
                    }
                    if let Some(url) = cli::agy_login_link(&line) {
                        let _ = tx_line.send(Event::Gravity(Box::new(GravityEvent::LoginUrl {
                            flow_id,
                            url,
                        })));
                    }
                    if let Ok(mut t) = tail_buf.lock() {
                        t.push_str(&line);
                        if t.len() > 4096 {
                            let cut = t.len() - 4096;
                            let safe = t.ceil_char_boundary(cut);
                            t.drain(..safe);
                        }
                    }
                    line.clear();
                }
            })
        };

        let out_t = spawn_reader(Box::new(stdout), tx.clone(), tail.clone());
        let err_t = spawn_reader(Box::new(stderr), tx.clone(), tail.clone());

        self.worker = Some(thread::spawn(move || {
            let status = loop {
                let exited = {
                    let mut guard = handle.child.lock().unwrap();
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(s)) => {
                                *guard = None;
                                Some(Ok(s))
                            }
                            Ok(None) => None,
                            Err(e) => {
                                *guard = None;
                                Some(Err(e))
                            }
                        },
                        None => Some(Err(std::io::Error::other("missing child"))),
                    }
                };
                if let Some(done) = exited {
                    break done;
                }
                thread::sleep(Duration::from_millis(80));
            };
            // Descendants may inherit the pipe. Never hold up cancellation or
            // leave the temporary login directory alive for a missing EOF.
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !out_t.is_finished() || !err_t.is_finished() {
                if handle.cancelled.load(Ordering::SeqCst) || std::time::Instant::now() >= deadline
                {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            if out_t.is_finished() {
                let _ = out_t.join();
            }
            if err_t.is_finished() {
                let _ = err_t.join();
            }

            if handle.cancelled.load(Ordering::SeqCst) {
                return;
            }

            let outcome = match status {
                Ok(s) if s.success() => finish_login_background(sandbox.path(), previous),
                Ok(_) => {
                    let text = tail
                        .lock()
                        .map(|t| t.to_ascii_lowercase())
                        .unwrap_or_default();
                    if text.contains("invalid_grant")
                        || text.contains("invalid code")
                        || text.contains("code expired")
                    {
                        Err("授权码无效或已过期，请重新发起登录并粘贴最新授权码。".to_owned())
                    } else if text.contains("network")
                        || text.contains("timeout")
                        || text.contains("dial")
                    {
                        Err("无法连接 Google 登录服务，请检查网络或代理设置。".to_owned())
                    } else {
                        Err("Google 登录未完成，请重试。".to_owned())
                    }
                }
                Err(_) => Err("等待登录进程结束失败，请重试。".to_owned()),
            };

            if handle.cancelled.load(Ordering::SeqCst) {
                return;
            }

            drop(sandbox);
            let _ = tx.send(Event::Gravity(Box::new(GravityEvent::LoginCompleted {
                flow_id,
                result: outcome.map(Box::new),
            })));
        }));

        Ok(self.view())
    }

    pub fn on_url(&mut self, flow_id: u64, url: String) -> bool {
        if self.flow_id != flow_id || !self.busy() || self.url.is_some() {
            return false;
        }
        self.url = Some(url);
        self.state = "waiting".to_owned();
        self.message = Some(
            "请在浏览器完成 Google 登录，然后将页面显示的授权码或回调链接粘贴到下方。".to_owned(),
        );
        true
    }

    pub fn submit(&mut self, pasted: &str) -> Result<V> {
        if !self.busy() || self.state != "waiting" {
            return Err("请先等待 Google 登录链接就绪后再提交授权码。".into());
        }
        if self.answered {
            return Err("授权码已提交，请等待官方完成校验。".into());
        }
        let answer = cli::agy_login_answer(pasted)
            .ok_or("请粘贴 Google 登录完成后显示的授权码，或回调页面完整地址。")?;
        let active = self.active.as_ref().ok_or("当前没有进行中的登录流程。")?;
        let mut stdin_guard = active.stdin.lock().unwrap();
        let mut stdin = stdin_guard
            .take()
            .ok_or("登录输入通道已关闭，请重新开始。")?;
        writeln!(stdin, "{answer}").map_err(|_| "发送授权码失败，请重试。")?;
        let _ = stdin.flush();
        drop(stdin);
        self.answered = true;
        self.state = "verifying".to_owned();
        self.message = Some("正在校验授权码并读取账号信息…".to_owned());
        Ok(self.view())
    }

    pub fn cancel(&mut self, state: &str, message: &str) -> V {
        if let Some(active) = self.active.take() {
            active.kill();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.state = state.to_owned();
        self.url = None;
        self.answered = false;
        self.deadline = 0;
        self.error = if state == "error" || state == "expired" {
            Some(message.to_owned())
        } else {
            None
        };
        self.message = Some(message.to_owned());
        self.view()
    }

    pub fn finish(&mut self, flow_id: u64, email: Option<String>, kept_current: bool) -> bool {
        if self.flow_id != flow_id {
            return false;
        }
        self.active = None;
        self.url = None;
        self.deadline = 0;
        self.state = "done".to_owned();
        self.error = None;
        self.saved_email = email;
        self.kept_current = kept_current;
        self.message = Some(if kept_current {
            "已保存新账号；当前 Antigravity 登录未改变，可在列表中一键切换。".to_owned()
        } else {
            "Antigravity 账号已保存并设为当前登录。".to_owned()
        });
        true
    }

    pub fn fail(&mut self, flow_id: u64, error: String) -> bool {
        if self.flow_id != flow_id {
            return false;
        }
        self.active = None;
        self.url = None;
        self.deadline = 0;
        self.state = "error".to_owned();
        self.error = Some(error.clone());
        self.message = Some(error);
        true
    }

    pub fn check_timeout(&mut self) -> bool {
        if self.busy() && self.deadline > 0 && ms() >= self.deadline {
            self.cancel("expired", "登录已超时，请重新发起并尽快粘贴授权码。");
            return true;
        }
        false
    }
}

fn finish_login_background(
    home: &Path,
    previous: Option<Zeroizing<String>>,
) -> std::result::Result<CompletedLogin, String> {
    let mut parsed = cred::isolated_login(home).map_err(|e| e.message)?;
    if parsed.subject().is_none() || parsed.best_email().is_none() {
        if let Ok(identity) = cred::fetch_google_identity(&parsed.access_token) {
            parsed.identity = Some(identity);
        }
    }
    Ok(CompletedLogin {
        credential: parsed,
        usage: None,
        previous,
    })
}

#[cfg(windows)]
fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let owned = Owned::new(handle);
        let mut buf = vec![0u16; 4096];
        let mut size = buf.len() as u32;
        QueryFullProcessImageNameW(
            *owned,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
        String::from_utf16(&buf[..size as usize]).ok()
    }
}

/// Stops only the primary (non-isolated) Antigravity Desktop process tree(s),
/// never touching isolated CoGravity space windows.
#[cfg(windows)]
pub fn stop_primary_antigravity(root: &Path, spaces: &[Space], exe: &Path) -> Result<()> {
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
    let live = co::scan_antigravity_processes(root, &profiles, Some(exe));
    if !live.main_running {
        return Ok(());
    }
    let isolated_roots: HashSet<u32> = live.spaces.values().map(|m| m.root_pid).collect();
    let target_exe = exe.to_string_lossy().to_ascii_lowercase();

    let mut all_matching: Vec<(u32, u32)> = Vec::new();
    let mut matching_pids: HashSet<u32> = HashSet::new();
    unsafe {
        let snap = Owned::new(
            CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
                .map_err(|_| "无法检查 Antigravity 进程状态。")?,
        );
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(*snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if name.eq_ignore_ascii_case("Antigravity.exe") {
                    let matches_exe = process_image_path(entry.th32ProcessID)
                        .is_some_and(|p| p.to_ascii_lowercase() == target_exe);
                    if matches_exe {
                        matching_pids.insert(entry.th32ProcessID);
                        all_matching.push((entry.th32ProcessID, entry.th32ParentProcessID));
                    }
                }
                match Process32NextW(*snap, &mut entry) {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                    Err(_) => break,
                }
            }
        }
    }

    let primary_roots: Vec<u32> = all_matching
        .into_iter()
        .filter(|(pid, parent)| !matching_pids.contains(parent) && !isolated_roots.contains(pid))
        .map(|(pid, _)| pid)
        .collect();

    // Do not stop every matching executable when independent profiles
    // make the primary ambiguous. Confirm shutdown before changing login.
    let failed = "无法关闭 Antigravity 主窗口，请手动退出后重试。";
    let [pid] = primary_roots.as_slice() else {
        return Err(failed.into());
    };
    co::stop_space_gracefully(*pid).map_err(|_| failed)?;
    if co::scan_antigravity_processes(root, &profiles, Some(exe)).main_running {
        return Err(failed.into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_antigravity_pids(app: &Path) -> Result<(Vec<i32>, Vec<i32>)> {
    let uid = unsafe { libc::getuid() }.to_string();
    let out = crate::services::run(&json!(["/bin/ps", ["-u", uid, "-o", "pid=,comm="], 5000]))?;
    let text = out.as_str().unwrap_or("");
    let main_exe = app
        .join("Contents/MacOS/Antigravity")
        .to_string_lossy()
        .into_owned();
    let ls_exe = app
        .join("Contents/Resources/bin/language_server")
        .to_string_lossy()
        .into_owned();
    let mut main_pids = Vec::new();
    let mut ls_pids = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some((pid_str, comm)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<i32>() else {
            continue;
        };
        if pid <= 1 {
            continue;
        }
        let path = comm.trim();
        if path == main_exe || path.ends_with("/Antigravity.app/Contents/MacOS/Antigravity") {
            main_pids.push(pid);
        } else if path == ls_exe
            || path.ends_with("/Antigravity.app/Contents/Resources/bin/language_server")
        {
            ls_pids.push(pid);
        }
    }
    Ok((main_pids, ls_pids))
}

#[cfg(target_os = "macos")]
pub fn is_primary_antigravity_running(app: &Path) -> bool {
    macos_antigravity_pids(app).is_ok_and(|(main_pids, _)| !main_pids.is_empty())
}

#[cfg(target_os = "macos")]
pub fn stop_primary_antigravity(app: &Path) -> Result<()> {
    let (main_pids, _) = macos_antigravity_pids(app)?;
    if main_pids.is_empty() {
        return Ok(());
    }
    for pid in main_pids {
        unsafe {
            let _ = libc::kill(pid, libc::SIGTERM);
        }
    }
    for _ in 0..60 {
        thread::sleep(Duration::from_millis(200));
        if let Ok((main, ls)) = macos_antigravity_pids(app) {
            if main.is_empty() && ls.is_empty() {
                return Ok(());
            }
        }
    }
    Err("无法关闭 Antigravity 主窗口，请手动退出后重试。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_flow_ignores_stale_flow_ids_and_tracks_restore_state() {
        let mut flow = AuthFlow {
            flow_id: 2,
            state: "starting".to_owned(),
            ..Default::default()
        };
        assert!(!flow.on_url(1, "https://accounts.google.com/o/oauth2/v2/auth".into()));
        assert_eq!(flow.state, "starting");
        assert!(flow.on_url(2, "https://accounts.google.com/o/oauth2/v2/auth".into()));
        assert_eq!(flow.state, "waiting");
        assert!(!flow.finish(1, Some("stale@example.com".into()), true));
        assert!(!flow.fail(1, "stale error".into()));
        assert_eq!(flow.state, "waiting");
        assert!(flow.finish(2, Some("new@example.com".into()), false));
        assert_eq!(flow.state, "done");
        assert!(!flow.kept_current);
        assert_eq!(flow.saved_email.as_deref(), Some("new@example.com"));
    }
}
