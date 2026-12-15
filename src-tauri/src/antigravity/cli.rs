//! Official Antigravity CLI (`agy`) discovery, version probe, OAuth URL/code validation,
//! and silent quota reading (`agy usage --output-format json`).
use super::vault::{UsageBucket, UsageSnapshot};
use crate::{auth::ms, Result};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value as V;
#[cfg(windows)]
use std::collections::HashMap;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::{
    core::Owned,
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, FILETIME},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetProcessTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_TERMINATE,
            },
        },
    },
};
#[cfg(windows)]
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    RegKey,
};
use zeroize::Zeroizing;

pub const INSTALL_DOCS_URL: &str = "https://antigravity.google/docs/getting-started/?tab=cli";
const OAUTH_CALLBACK_URL: &str = "https://antigravity.google/oauth-callback";
const MAX_OAUTH_CHARS: usize = 16_384;
const MAX_USAGE_BYTES: usize = 512 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MIN_USAGE_VERSION: (u64, u64, u64) = (1, 1, 11);
const MIN_SILENT_USAGE_VERSION: (u64, u64, u64) = (1, 5, 22);
const PROBE_DIR_PREFIX: &str = "usage-probe-";
const MAX_TOKEN_FILE_BYTES: usize = 64 * 1024;

pub struct IsolatedUsageResult {
    pub usage: Result<UsageSnapshot>,
    pub updated_raw: Option<Zeroizing<String>>,
}

pub(super) fn isolated_home(parent: &Path) -> Result<tempfile::TempDir> {
    fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(PROBE_DIR_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir_in(parent)?;
    #[cfg(windows)]
    restrict_profile(dir.path())?;
    Ok(dir)
}

// Set a protected, inheritable ACL on the empty scratch directory before
// any credential is written. Fail closed on filesystems without ACL support.
#[cfg(windows)]
fn restrict_profile(path: &Path) -> Result<()> {
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS},
        Security::{
            Authorization::*, GetTokenInformation, TokenUser, CONTAINER_INHERIT_ACE,
            DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION,
            TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::FILE_ALL_ACCESS,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let denied = "无法设置 Antigravity 临时目录权限。";
    // SAFETY: TOKEN_USER plus the SID live in pointer-aligned storage until
    // SetEntriesInAclW has copied the SID. Free its ACL with LocalFree.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(denied.into());
        }
        let mut size = 0;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut size);
        let mut data = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let ok = size as usize >= size_of::<TOKEN_USER>()
            && GetTokenInformation(token, TokenUser, data.as_mut_ptr().cast(), size, &mut size)
                != 0;
        CloseHandle(token);
        if !ok {
            return Err(denied.into());
        }
        let user = &*data.as_ptr().cast::<TOKEN_USER>();
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_ALL_ACCESS,
            grfAccessMode: SET_ACCESS,
            grfInheritance: CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: user.User.Sid.cast(),
                ..Default::default()
            },
        };
        let mut acl = null_mut();
        if SetEntriesInAclW(1, &entry, null(), &mut acl) != ERROR_SUCCESS || acl.is_null() {
            return Err(denied.into());
        }
        let status = SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        );
        LocalFree(acl.cast());
        if status != ERROR_SUCCESS {
            return Err(denied.into());
        }
    }
    Ok(())
}

struct TokenFileGuard {
    path: PathBuf,
}

impl Drop for TokenFileGuard {
    fn drop(&mut self) {
        if let Ok(meta) = fs::symlink_metadata(&self.path) {
            if meta.is_file() {
                let len = (meta.len() as usize).min(MAX_TOKEN_FILE_BYTES);
                if len > 0 {
                    let _ = fs::write(&self.path, vec![0u8; len]);
                }
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

/// Removes any leftover isolated usage probe directories from an interrupted prior run.
pub fn cleanup_stale_probes(sandbox_parent: &Path) {
    let Ok(entries) = fs::read_dir(sandbox_parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|s| s.starts_with(PROBE_DIR_PREFIX))
        {
            // Do not traverse an interrupted profile's child links to scrub
            // individual files. Remove only this directory tree.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliInfo {
    pub installed: bool,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    pub supports_usage: bool,
    pub supports_silent_usage: bool,
    pub install_url: String,
}

impl Default for CliInfo {
    fn default() -> Self {
        Self {
            installed: false,
            path: None,
            version: None,
            supports_usage: false,
            supports_silent_usage: false,
            install_url: INSTALL_DOCS_URL.to_owned(),
        }
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let mut digits = raw.chars().peekable();
    while let Some(&c) = digits.peek() {
        if c.is_ascii_digit() {
            break;
        }
        digits.next();
    }
    let tail: String = digits.collect();
    let token = tail.split_whitespace().next()?;
    let core = token.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

#[cfg(windows)]
fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                if let Ok(val) = env::var(name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
fn registry_path_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let sources = [
        (HKEY_CURRENT_USER, "Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ];
    for (hive, subkey) in sources {
        if let Ok(key) = RegKey::predef(hive).open_subkey(subkey) {
            if let Ok(raw) = key.get_value::<String, _>("Path") {
                let expanded = expand_env_vars(&raw);
                for entry in env::split_paths(&expanded) {
                    if entry.is_absolute() {
                        dirs.push(entry);
                    }
                }
            }
        }
    }
    dirs
}

#[cfg(windows)]
pub fn discover_agy() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        if local.is_absolute() {
            candidates.push(local.join("agy").join("bin").join("agy.exe"));
        }
    }
    if let Some(home) = env::home_dir() {
        if home.is_absolute() {
            candidates.push(home.join(".local").join("bin").join("agy.exe"));
            candidates.push(home.join(".agy").join("bin").join("agy.exe"));
        }
    }
    for dir in registry_path_dirs() {
        candidates.push(dir.join("agy.exe"));
        candidates.push(dir.join("agy.cmd"));
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            if dir.is_absolute() {
                candidates.push(dir.join("agy.exe"));
                candidates.push(dir.join("agy.cmd"));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(target_os = "macos")]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .is_some_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
}

#[cfg(target_os = "macos")]
pub fn discover_agy() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = env::home_dir().filter(|p| p.is_absolute()) {
        candidates.push(home.join(".local/bin/agy"));
        candidates.push(home.join(".agy/bin/agy"));
        candidates.push(home.join("Applications/Antigravity.app/Contents/Resources/bin/agy"));
        candidates.push(home.join("Applications/Antigravity.app/Contents/Resources/app/bin/agy"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/agy"));
    candidates.push(PathBuf::from("/usr/local/bin/agy"));
    candidates.push(PathBuf::from(
        "/Applications/Antigravity.app/Contents/Resources/bin/agy",
    ));
    candidates.push(PathBuf::from(
        "/Applications/Antigravity.app/Contents/Resources/app/bin/agy",
    ));
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            if dir.is_absolute() {
                candidates.push(dir.join("agy"));
            }
        }
    }
    candidates.into_iter().find(|p| is_executable_file(p))
}

#[cfg(windows)]
fn process_creation_time(pid: u32) -> Option<u64> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let owned = Owned::new(handle);
        let mut created = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        GetProcessTimes(*owned, &mut created, &mut exit, &mut kernel, &mut user).ok()?;
        Some(((created.dwHighDateTime as u64) << 32) | (created.dwLowDateTime as u64))
    }
}

/// Terminates a spawned CLI process and any descendants (such as `.cmd` wrapper children).
#[cfg(windows)]
pub fn kill_process_tree(root_pid: u32) {
    let Some(root_created) = process_creation_time(root_pid) else {
        return;
    };
    let mut pairs = Vec::new();
    unsafe {
        let Ok(raw_snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let snap = Owned::new(raw_snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(*snap, &mut entry).is_ok() {
            loop {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                match Process32NextW(*snap, &mut entry) {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                    Err(_) => break,
                }
            }
        }
    }

    let mut owned = HashMap::new();
    owned.insert(root_pid, root_created);
    let mut order = vec![root_pid];
    loop {
        let before = owned.len();
        for &(pid, parent) in &pairs {
            if owned.contains_key(&pid) {
                continue;
            }
            if let Some(&parent_created) = owned.get(&parent) {
                if let Some(child_created) = process_creation_time(pid) {
                    if child_created >= parent_created {
                        owned.insert(pid, child_created);
                        order.push(pid);
                    }
                }
            }
        }
        if owned.len() == before {
            break;
        }
    }

    for pid in order.into_iter().rev() {
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let owned = Owned::new(handle);
                let _ = TerminateProcess(*owned, 1);
            }
        }
    }
}

/// Terminates a spawned CLI process group and any descendants on Unix/macOS.
#[cfg(unix)]
pub fn kill_process_tree(root_pid: u32) {
    if root_pid == 0 || root_pid > i32::MAX as u32 {
        return;
    }
    unsafe {
        let _ = libc::kill(-(root_pid as libc::pid_t), libc::SIGKILL);
    }
}

fn run_capture(
    exe: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<(i32, String, String)> {
    run_capture_with_env(exe, args, timeout, max_bytes, &[], None)
}

fn run_capture_with_env(
    exe: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
    extra_env: &[(&str, String)],
    cwd: Option<&Path>,
) -> Result<(i32, String, String)> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .env_remove("AGY_ADC_AUTH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|_| "无法启动 Antigravity CLI (agy)。")?;
    let stdout = child.stdout.take().ok_or("无法读取 CLI 输出。")?;
    let stderr = child.stderr.take().ok_or("无法读取 CLI 错误输出。")?;

    let read_stream = |mut reader: Box<dyn Read + Send>, cap: usize| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = reader.by_ref().take((cap + 1) as u64).read_to_end(&mut buf);
            if buf.len() > cap {
                buf.truncate(cap);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };

    let out_handle = read_stream(Box::new(stdout), max_bytes);
    let err_handle = read_stream(Box::new(stderr), 64 * 1024);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_tree(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Antigravity CLI 执行超时，请稍后重试。".into());
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                kill_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err("等待 Antigravity CLI 结束失败。".into());
            }
        }
    };

    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    Ok((status.code().unwrap_or(-1), out, err))
}

pub fn probe_cli() -> CliInfo {
    let Some(exe) = discover_agy() else {
        return CliInfo::default();
    };
    let version_raw = run_capture(&exe, &["--version"], Duration::from_secs(5), 4096)
        .ok()
        .filter(|(code, _, _)| *code == 0)
        .map(|(_, out, err)| {
            let trimmed = out.trim();
            if trimmed.is_empty() {
                err.trim().to_owned()
            } else {
                trimmed.to_owned()
            }
        });
    let parsed = version_raw.as_deref().and_then(parse_semver);
    let version = parsed.map(|(a, b, c)| format!("{a}.{b}.{c}"));
    let supports_usage = parsed.is_some_and(|v| v >= MIN_USAGE_VERSION);
    let supports_silent_usage = parsed.is_some_and(|v| v >= MIN_SILENT_USAGE_VERSION);
    CliInfo {
        installed: true,
        path: Some(exe.to_string_lossy().into_owned()),
        version,
        supports_usage,
        supports_silent_usage,
        install_url: INSTALL_DOCS_URL.to_owned(),
    }
}

/// Validates a Google OAuth sign-in URL printed by `agy acp --login`.
pub fn agy_login_link(line: &str) -> Option<String> {
    let link = line.trim();
    if link.is_empty() || link.len() > MAX_OAUTH_CHARS || link.chars().any(char::is_whitespace) {
        return None;
    }
    let url = tauri::Url::parse(link).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("accounts.google.com")
        || !matches!(url.path(), "/o/oauth2/auth" | "/o/oauth2/v2/auth")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let single = |key: &str| -> Option<String> {
        let mut vals = url
            .query_pairs()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned());
        let first = vals.next()?;
        if vals.next().is_some() {
            return None;
        }
        Some(first)
    };
    let response_type = single("response_type")?;
    let redirect_uri = single("redirect_uri")?;
    let state = single("state")?;
    if response_type != "code"
        || redirect_uri != OAUTH_CALLBACK_URL
        || state.is_empty()
        || state.len() > 512
        || state.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(link.to_owned())
}

/// Validates the authorization code or callback URL pasted by the user.
pub fn agy_login_answer(pasted: &str) -> Option<String> {
    let answer = pasted.trim();
    if answer.is_empty()
        || answer.len() > MAX_OAUTH_CHARS
        || answer.chars().any(|c| c < ' ' || c == '\x7f')
    {
        return None;
    }
    if let Ok(url) = tauri::Url::parse(answer) {
        let origin_path = format!(
            "{}://{}{}",
            url.scheme(),
            url.host_str().unwrap_or_default(),
            url.path()
        );
        let has_code = url
            .query_pairs()
            .any(|(k, v)| k == "code" && !v.trim().is_empty());
        return (origin_path == OAUTH_CALLBACK_URL && has_code).then(|| answer.to_owned());
    }
    (!answer.chars().any(char::is_whitespace)).then(|| answer.to_owned())
}

fn parse_reset_time(raw: Option<&str>) -> Option<i64> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    let parsed = DateTime::parse_from_rfc3339(text).ok()?;
    let ms = parsed.timestamp_millis();
    (ms > 0).then_some(ms)
}

pub fn parse_usage_json(stdout: &str, checked_at: i64) -> Option<UsageSnapshot> {
    let trimmed = stdout.trim();
    let root: V = serde_json::from_str(trimmed).ok().or_else(|| {
        trimmed
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str::<V>(line.trim()).ok())
    })?;

    let groups = root.pointer("/command/data/groups").and_then(V::as_array)?;

    let mut buckets = Vec::new();
    for group in groups {
        let group_name = group
            .get("name")
            .and_then(V::as_str)
            .unwrap_or("Antigravity")
            .trim()
            .to_owned();
        let Some(raw_buckets) = group.get("buckets").and_then(V::as_array) else {
            continue;
        };
        for raw in raw_buckets {
            if raw.get("disabled").and_then(V::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = raw.get("id").and_then(V::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(fraction) = raw
                .get("remaining_fraction")
                .and_then(V::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let clamped = fraction.clamp(0.0, 1.0);
            let remaining_percent = (clamped * 100.0).round();
            let used_percent = (100.0 - remaining_percent).clamp(0.0, 100.0);
            let window = raw
                .get("window")
                .and_then(V::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            let name = raw
                .get("name")
                .and_then(V::as_str)
                .unwrap_or(id)
                .trim()
                .to_owned();
            let resets_at = parse_reset_time(raw.get("reset_time").and_then(V::as_str));
            buckets.push(UsageBucket {
                id: id.to_owned(),
                group: group_name.clone(),
                name,
                window,
                used_percent,
                remaining_percent,
                resets_at,
            });
        }
    }

    if buckets.is_empty() {
        return None;
    }

    let summary = root
        .get("response")
        .and_then(V::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(UsageSnapshot {
        checked_at,
        buckets,
        summary,
    })
}

fn usage_cli_args(cli: &CliInfo) -> &'static [&'static str] {
    if cli.supports_silent_usage {
        &["usage", "--output-format", "json"]
    } else {
        &[
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            "20s",
        ]
    }
}

fn classify_usage_error(code: i32, out: &str, err: &str) -> crate::Fail {
    let combined = format!("{out}\n{err}").to_ascii_lowercase();
    if combined.contains("not signed in")
        || combined.contains("sign in")
        || combined.contains("invalid_token")
        || combined.contains("unauthenticated")
        || combined.contains("invalid_grant")
    {
        return crate::Fail::new("AGY_AUTH", "该账号登录凭证已失效，请重新登录。");
    }
    if code != 0 {
        return "暂时无法读取 Antigravity 额度，请稍后重试。".into();
    }
    "未返回可用的 Antigravity 额度数据。".into()
}

pub(super) fn isolated_home_env(sandbox: &Path) -> Vec<(&'static str, String)> {
    let home_str = sandbox.to_string_lossy().into_owned();
    let mut vars = vec![
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".to_owned()),
        ("USERPROFILE", home_str.clone()),
        ("HOME", home_str.clone()),
    ];
    let bytes = home_str.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        vars.push(("HOMEDRIVE", home_str[..2].to_owned()));
        vars.push(("HOMEPATH", home_str[2..].to_owned()));
    }
    vars
}

/// Queries quota for current and standby Antigravity accounts by running official `agy usage`
/// inside an isolated temporary HOME with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, never touching
/// Windows Credential Manager or the active desktop session.
pub fn fetch_usage_for_credential(
    cli: &CliInfo,
    sandbox_parent: &Path,
    raw_credential: &str,
) -> Result<IsolatedUsageResult> {
    if !cli.installed {
        return Err("尚未安装官方 Antigravity CLI (agy)。".into());
    }
    if !cli.supports_usage {
        return Err("当前 Antigravity CLI 版本过旧，请更新到 1.1.11 及以上。".into());
    }
    let path = cli
        .path
        .as_deref()
        .map(PathBuf::from)
        .ok_or("未找到 Antigravity CLI 路径。")?;

    let sandbox = isolated_home(sandbox_parent)?;
    let cli_dir = sandbox.path().join(".gemini").join("antigravity-cli");
    fs::create_dir_all(&cli_dir)?;
    let token_path = cli_dir.join("antigravity-oauth-token");
    let _guard = TokenFileGuard {
        path: token_path.clone(),
    };
    #[cfg(unix)]
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&token_path)?;
        f.write_all(raw_credential.as_bytes())?;
    }
    #[cfg(not(unix))]
    fs::write(&token_path, raw_credential)?;

    let extra_env = isolated_home_env(sandbox.path());
    // A failed quota response (including a timeout) can still follow a
    // successful credential rotation. Inspect the file before the guard drops.
    let output = run_capture_with_env(
        &path,
        usage_cli_args(cli),
        Duration::from_secs(30),
        MAX_USAGE_BYTES,
        &extra_env,
        Some(sandbox.path()),
    );

    let updated_raw = fs::symlink_metadata(&token_path)
        .ok()
        .filter(|m| m.is_file() && m.len() as usize <= MAX_TOKEN_FILE_BYTES)
        .and_then(|_| fs::read_to_string(&token_path).ok())
        .filter(|after| after != raw_credential)
        .map(Zeroizing::new);

    let usage = output.and_then(|(code, out, err)| {
        parse_usage_json(&out, ms()).ok_or_else(|| classify_usage_error(code, &out, &err))
    });
    Ok(IsolatedUsageResult { usage, updated_raw })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_google_oauth_links_and_pasted_answers() {
        let valid = "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=xyz123";
        assert_eq!(agy_login_link(valid).as_deref(), Some(valid));
        assert_eq!(
            agy_login_link("https://evil.example/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=1"),
            None
        );
        assert_eq!(
            agy_login_link("https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fevil.example%2Fcb&response_type=code&state=1"),
            None
        );

        assert_eq!(
            agy_login_answer("4/0AeanS0testCode123").as_deref(),
            Some("4/0AeanS0testCode123")
        );
        let cb = "https://antigravity.google/oauth-callback?state=xyz&code=4%2F0Test";
        assert_eq!(agy_login_answer(cb).as_deref(), Some(cb));
        assert_eq!(
            agy_login_answer("https://evil.example/oauth-callback?code=123"),
            None
        );
        assert_eq!(agy_login_answer("two words"), None);
        assert_eq!(agy_login_answer("line1\nline2"), None);
    }

    #[test]
    fn parses_real_agy_usage_json() {
        let sample = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models","duration_seconds":0,"num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.966,"reset_time":"2026-12-20T03:26:04Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.896,"reset_time":"2026-12-13T19:41:43Z"},{"id":"disabled-pool","name":"Disabled","window":"weekly","remaining_fraction":1,"disabled":true}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.75}]}]}}}"#;
        let parsed = parse_usage_json(sample, 12345).unwrap();
        assert_eq!(parsed.checked_at, 12345);
        assert_eq!(parsed.buckets.len(), 4);
        assert_eq!(parsed.buckets[0].id, "gemini-weekly");
        assert_eq!(parsed.buckets[0].remaining_percent, 97.0);
        assert_eq!(parsed.buckets[0].used_percent, 3.0);
        assert!(parsed.buckets[0].resets_at.is_some());
        assert_eq!(parsed.buckets[3].id, "3p-5h");
        assert_eq!(parsed.buckets[3].remaining_percent, 75.0);
        assert_eq!(parse_semver("1.5.30"), Some((1, 5, 30)));
        assert_eq!(parse_semver("agy version 1.5.22-beta.1"), Some((1, 5, 22)));
    }

    #[test]
    fn isolated_home_env_sets_file_storage_and_windows_drive() {
        let envs = isolated_home_env(Path::new(r"C:\Users\demo\probe-1"));
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && v == "1"));
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "USERPROFILE" && v == r"C:\Users\demo\probe-1"));
        assert!(envs.iter().any(|(k, v)| *k == "HOMEDRIVE" && v == "C:"));
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "HOMEPATH" && v == r"\Users\demo\probe-1"));
    }

    #[test]
    fn isolated_profile_is_writable_by_this_user_and_removed_on_drop() {
        let parent = tempfile::tempdir().unwrap();
        let profile = isolated_home(parent.path()).unwrap();
        let child = profile.path().join("test");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("synthetic"), "dummy").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(profile.path()).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        drop(profile);
        assert!(!child.exists());
    }

    #[test]
    fn cleanup_stale_probes_removes_probe_dirs_only() {
        let tmp = tempfile::tempdir().unwrap();
        let stale = tmp.path().join("usage-probe-abc");
        let token_dir = stale.join(".gemini").join("antigravity-cli");
        fs::create_dir_all(&token_dir).unwrap();
        fs::write(token_dir.join("antigravity-oauth-token"), "secret").unwrap();
        let keep = tmp.path().join("spaces");
        fs::create_dir_all(&keep).unwrap();

        cleanup_stale_probes(tmp.path());
        assert!(!stale.exists());
        assert!(keep.exists());
    }
}
