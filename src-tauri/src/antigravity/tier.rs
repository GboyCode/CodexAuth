//! agy usage does not include plan_tier. Collect that optional field from
//! the official status line in a separate, non-interactive local profile.
use super::{cli, cred, vault, Core};
use crate::auth::ms;
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const DAY: i64 = 86_400_000;
const RESULT: &str = ".capyswitch-plan";
const EXPECTED: &str = "CAPYSWITCH_EXPECTED_IDENTITY";
const TIMEOUT: Duration = Duration::from_secs(25);

fn identity(email: &str) -> String {
    format!("{:x}", Sha256::digest(email.trim().to_ascii_lowercase()))
}

fn label(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "pro" | "google ai pro" => Some("Google AI Pro"),
        "ultra" | "google ai ultra" => Some("Google AI Ultra"),
        "plus" | "google ai plus" => Some("Google AI Plus"),
        "free" | "google ai free" => Some("Free"),
        "enterprise" | "gemini enterprise" => Some("Gemini Enterprise"),
        _ => None,
    }
}

fn matched_plan(input: &Value, expected: &str) -> Option<&'static str> {
    let email = input.get("email")?.as_str()?.trim();
    if email.is_empty() || identity(email) != expected {
        return None;
    }
    label(input.get("plan_tier")?.as_str()?)
}

// Called by agy instead of launching another Tauri instance. Never persist
// the full status line (which can contain email, paths and conversation text).
pub fn status_line() {
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("USERPROFILE"));
    let (Ok(expected), Some(home)) = (env::var(EXPECTED), home) else {
        return;
    };
    let home = PathBuf::from(home);
    if !home.is_absolute()
        || !cred::forces_file_store()
        || !home
            .file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with("usage-probe-"))
    {
        return;
    }
    let Ok(input) = serde_json::from_reader(io::stdin().lock().take(128 * 1024)) else {
        return;
    };
    if let Some(plan) = matched_plan(&input, &expected) {
        if let Ok(mut f) = fs::File::create_new(home.join(RESULT)) {
            let _ = f.write_all(plan.as_bytes());
        }
    }
}

// The quota worker alone owns token rotation. This profile gets only the
// short-lived login, never the refresh token, and cannot update the vault.
fn session(credential: &cred::NativeCredential, now: i64) -> Option<Zeroizing<String>> {
    if credential.expires_at? <= now + 120_000 {
        return None;
    }
    let mut data: Value = serde_json::from_str(&credential.contents).ok()?;
    // Credential parsing accepts mixed-case legacy field names, too.
    let obj = data.as_object_mut()?;
    obj.retain(|k, _| !k.eq_ignore_ascii_case("refresh_token"));
    for (key, value) in obj {
        if key.eq_ignore_ascii_case("token") {
            value
                .as_object_mut()?
                .retain(|k, _| !k.eq_ignore_ascii_case("refresh_token"));
        }
    }
    Some(Zeroizing::new(data.to_string()))
}

fn plan_command(exe: &Path, home: &Path, settings: &Value) -> Option<CommandBuilder> {
    // agy invokes cmd /c on Windows. Quoted executable paths embedded in
    // the command can be escaped as \" by the caller, which cmd treats
    // literally. Keep the status command a single token, with no PATH lookup.
    if cfg!(windows) {
        fs::write(
            home.join("plan-status.cmd"),
            include_bytes!("plan-status.cmd"),
        )
        .ok()?;
    }
    // ConPTY starts executables directly. Use a fixed command and a private
    // CLI settings file for batch launchers, never interpolate JSON into cmd.
    if cfg!(windows)
        && exe
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
    {
        let shell = PathBuf::from(env::var_os("SystemRoot")?)
            .join("System32")
            .join("cmd.exe");
        if !shell.is_absolute() || !exe.is_absolute() {
            return None;
        }
        fs::write(
            home.join(".gemini/antigravity-cli/settings.json"),
            settings.to_string(),
        )
        .ok()?;
        fs::write(home.join("plan.cmd"), b"@\"%CAPYSWITCH_AGY_LAUNCHER%\"\r\n").ok()?;
        let mut command = CommandBuilder::new(shell);
        command.env_clear();
        command.env("CAPYSWITCH_AGY_LAUNCHER", exe);
        command.args(["/d", "/v:off", "/c", r".\plan.cmd"]);
        return Some(command);
    }
    let mut command = CommandBuilder::new(exe);
    command.env_clear();
    command.arg("--settings");
    if cfg!(windows) {
        fs::write(home.join("plan-settings.json"), settings.to_string()).ok()?;
        command.arg(r".\plan-settings.json");
    } else {
        command.arg(settings.to_string());
    }
    Some(command)
}

// Only answer terminal device queries, including those split across reads.
// Never send a keypress or retain a terminal transcript.
fn answer_queries(tail: &mut Vec<u8>, bytes: &[u8], writer: &mut impl Write) -> io::Result<()> {
    let previous = tail.len();
    tail.extend_from_slice(bytes);
    for end in previous + 1..=tail.len() {
        let seen = &tail[..end];
        if seen.ends_with(b"\x1b[6n") {
            writer.write_all(b"\x1b[1;1R")?;
        } else if seen.ends_with(b"\x1b]11;?") {
            writer.write_all(b"\x1b]11;rgb:0000/0000/0000\x1b\\")?;
        }
    }
    tail.drain(..tail.len().saturating_sub(5));
    Ok(())
}

fn probe(
    exe: &Path,
    parent: &Path,
    login: &str,
    expected: &str,
    cancel: &AtomicBool,
) -> Option<&'static str> {
    let sandbox = cli::isolated_home(parent).ok()?;
    let home = sandbox.path();
    let _token = cli::stage_token(home, login).ok()?;
    let callback = if cfg!(windows) {
        r".\plan-status.cmd"
    } else {
        r#""$CAPYSWITCH_STATUS_EXE" --capyswitch-plan-status"#
    };
    let settings = json!({"statusLine":{"type":"command","enabled":true,"command":callback}});
    let mut command = plan_command(exe, home, &settings)?;
    command.cwd(home);
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "SystemDrive",
        "ProgramData",
        "ALLUSERSPROFILE",
        "OS",
        "PROCESSOR_ARCHITECTURE",
        "LANG",
        "LC_ALL",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "ALL_PROXY",
        "https_proxy",
        "http_proxy",
        "no_proxy",
        "all_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    for (key, value) in cli::isolated_home_env(home) {
        command.env(key, value);
    }
    for key in [
        "TMPDIR",
        "TEMP",
        "TMP",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
    ] {
        command.env(key, home);
    }
    command.env("TERM", "xterm-256color");
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    command.env(
        "BROWSER",
        if cfg!(windows) {
            "NUL"
        } else {
            "/usr/bin/false"
        },
    );
    command.env("CAPYSWITCH_STATUS_EXE", env::current_exe().ok()?);
    command.env(EXPECTED, expected);
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 40,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .ok()?;
    let mut reader = pair.master.try_clone_reader().ok()?;
    let mut writer = pair.master.take_writer().ok()?;
    let mut child = pair.slave.spawn_command(command).ok()?;
    drop(pair.slave);
    let pid = child.process_id();
    let drain = thread::spawn(move || {
        let mut buf = [0; 8192];
        let mut tail = Vec::with_capacity(buf.len() + 5);
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if answer_queries(&mut tail, &buf[..n], &mut writer).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let start = Instant::now();
    let output = home.join(RESULT);
    let mut plan = None;
    while !cancel.load(Ordering::Acquire) && start.elapsed() < TIMEOUT {
        if let Ok(raw) = fs::read_to_string(&output) {
            plan = label(&raw);
            if plan.is_some() {
                break;
            }
        }
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let exited = matches!(child.try_wait(), Ok(Some(_)));
    if let Some(pid) = pid {
        // On Windows the open child handle pins the PID. On Unix only
        // signal a reaped leader's group if the PTY still identifies it.
        #[cfg(unix)]
        let owns_group = pair.master.process_group_leader() == Some(pid as libc::pid_t);
        #[cfg(windows)]
        let owns_group = true;
        if !exited || owns_group {
            cli::kill_process_tree(pid);
        }
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(pair.master);
    // Allow the reader to observe EOF without stalling shutdown indefinitely.
    let until = Instant::now() + Duration::from_millis(250);
    while !drain.is_finished() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    if drain.is_finished() {
        let _ = drain.join();
    }
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    // A short-lived launcher can exit between the file check and try_wait.
    if plan.is_none() {
        plan = fs::read_to_string(output).ok().and_then(|s| label(&s));
    }
    plan
}

struct Job {
    id: String,
    digest: String,
    subject: Option<String>,
    expected: String,
    cancel: Arc<AtomicBool>,
    handle: thread::JoinHandle<Option<&'static str>>,
}

struct Pending {
    id: String,
    retry_at: Option<i64>,
}

#[derive(Default)]
pub struct PlanQueue {
    pending: VecDeque<Pending>,
    retry: HashMap<String, i64>,
    running: Option<Job>,
}

impl PlanQueue {
    pub(super) fn state(
        &self,
        row: &vault::VaultAccount,
        cli: &cli::CliInfo,
    ) -> Option<&'static str> {
        if row.tier.is_some() || row.usage_error.is_some() || row.usage.is_none() {
            return None;
        }
        if cli.installed && !cli.supports_silent_usage {
            return Some("upgrade");
        }
        if self.running.as_ref().is_some_and(|job| job.id == row.id)
            || self
                .pending
                .iter()
                .any(|p| p.id == row.id && p.retry_at.is_none())
        {
            return Some("pending");
        }
        if self.retry.contains_key(&row.id)
            || row.email.is_none()
            || self.pending.iter().any(|p| p.id == row.id)
        {
            return Some("unavailable");
        }
        None
    }

    pub(super) fn allow_manual_retry(&mut self, id: &str) {
        self.retry.remove(id);
    }

    pub(super) fn queue(&mut self, row: &vault::VaultAccount, now: i64) {
        if row.email.is_none()
            || row.usage_error.is_some()
            || (row.tier.is_some()
                && row
                    .tier_checked_at
                    .is_some_and(|t| (0..DAY).contains(&(now.saturating_sub(t)))))
            || self.retry.get(&row.id).is_some_and(|t| now < *t)
            || self.running.as_ref().is_some_and(|job| job.id == row.id)
        {
            return;
        }
        // A new successful quota read may already have renewed the session.
        if let Some(pending) = self.pending.iter_mut().find(|p| p.id == row.id) {
            pending.retry_at = None;
        } else {
            self.pending.push_back(Pending {
                id: row.id.clone(),
                retry_at: None,
            });
        }
    }

    fn defer_once(&mut self, mut pending: Pending, now: i64) {
        if pending.retry_at.is_none() {
            pending.retry_at = Some(now + 150_000);
            self.pending.push_back(pending);
        }
    }

    pub(super) fn stop(&mut self) {
        self.pending.clear();
        if let Some(job) = self.running.take() {
            job.cancel.store(true, Ordering::Release);
            let _ = job.handle.join();
        }
    }
}

impl Core {
    fn finish_plan(&mut self, job: Job) {
        let plan = job.handle.join().ok().flatten();
        let Ok(root) = self.gravity_root() else {
            return;
        };
        let Ok(mut data) = vault::load(&root) else {
            return;
        };
        let Some(row) = data.accounts.iter_mut().find(|r| r.id == job.id) else {
            return;
        };
        if row.usage_error.is_some() {
            return;
        }
        // A matching Google subject survives token rotation. Without one,
        // repeat the check against the new credential rather than trust email.
        if row.email.as_deref().map(identity).as_ref() != Some(&job.expected)
            || row.subject != job.subject
            || (row.digest != job.digest
                && (job.subject.as_deref().is_none_or(str::is_empty) || plan.is_none()))
        {
            self.gravity_plans.queue(row, ms());
            return;
        }
        let Some(plan) = plan else {
            self.gravity_plans.retry.insert(job.id, ms() + 3_600_000);
            self.emit_gravity_changed();
            return;
        };
        row.tier = Some(plan.into());
        row.tier_checked_at = Some(ms());
        if vault::save(&root, &data).is_ok() {
            self.emit_gravity_changed();
        }
    }

    // Keep plan lookups serialized and outside the quota/login critical path.
    pub(super) fn tick_plans(&mut self) {
        if let Some(job) = &self.gravity_plans.running {
            if !job.handle.is_finished() {
                return;
            }
            let job = self.gravity_plans.running.take().unwrap();
            self.finish_plan(job);
        }
        if self.gravity_flow.busy()
            || self.gravity_auto.warning.is_some()
            || self.gravity_plans.pending.is_empty()
        {
            return;
        }
        let now = ms();
        let Some(index) = self
            .gravity_plans
            .pending
            .iter()
            .position(|p| p.retry_at.is_none_or(|t| t <= now))
        else {
            return;
        };
        let Some(info) = &self.gravity_cli else {
            return;
        };
        // The status line is optional. Attempt it on silent-capable builds
        // instead of rejecting clients older than our original test version.
        if !info.installed || info.version.is_none() || !info.supports_silent_usage {
            return;
        }
        let Some(exe) = info.path.as_deref().map(PathBuf::from) else {
            return;
        };
        let Ok(parent) = self.gravity_scratch() else {
            return;
        };
        let Ok(root) = self.gravity_root() else {
            return;
        };
        let pending = self.gravity_plans.pending.remove(index).unwrap();
        let Ok(data) = vault::load(&root) else {
            self.gravity_plans.defer_once(pending, now);
            return;
        };
        let Some(row) = data
            .accounts
            .iter()
            .find(|r| r.id == pending.id && r.usage_error.is_none())
        else {
            return;
        };
        let Some(expected) = row.email.as_deref().map(identity) else {
            return;
        };
        let login = self
            .gravity_probe_cipher(false)
            .ok()
            .and_then(|cipher| vault::decrypt_credentials(row, &cipher).ok())
            .and_then(|credential| session(&credential, now));
        let Some(login) = login else {
            self.gravity_plans.defer_once(pending, now);
            self.emit_gravity_changed();
            return;
        };
        self.gravity_plans.retry.retain(|_, t| *t > now);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let check = expected.clone();
        let handle = thread::spawn(move || probe(&exe, &parent, &login, &check, &flag));
        self.gravity_plans.running = Some(Job {
            id: pending.id,
            subject: row.subject.clone(),
            expected,
            digest: row.digest.clone(),
            cancel,
            handle,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn cmd_launcher_reads_settings_from_private_profile() {
        let root = tempfile::Builder::new()
            .prefix("agy with spaces ")
            .tempdir()
            .unwrap();
        let path = root.path().join("agy.cmd");
        fs::write(
            &path,
            concat!(
                "@echo off\r\n",
                "if not exist .gemini\\antigravity-cli\\settings.json exit /b 1\r\n",
                "if not exist plan-status.cmd exit /b 1\r\n",
                "if not \"%AGY_CLI_FORCE_FILE_TOKEN_STORAGE%\"==\"1\" exit /b 1\r\n",
                "> .capyswitch-plan echo Pro\r\n",
            ),
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(
            probe(&path, root.path(), "{}", "demo", &cancel),
            Some("Google AI Pro")
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn terminal_queries_are_answered_once_across_every_read_boundary() {
        let bytes = b"ignore\x1b[6n\x1b]11;?\x07";
        for split in 0..=bytes.len() {
            let mut tail = Vec::new();
            let mut output = Vec::new();
            for chunk in [&bytes[..split], &bytes[split..]] {
                answer_queries(&mut tail, chunk, &mut output).unwrap();
            }
            assert_eq!(output, b"\x1b[1;1R\x1b]11;rgb:0000/0000/0000\x1b\\");
        }
    }

    #[test]
    fn wait_for_a_recognized_plan_and_the_expected_account() {
        let key = identity("User@example.test");
        for event in [
            json!({"email":"user@example.test","quota":{}}),
            json!({"email":"someone@example.test","plan_tier":"Pro"}),
            json!({"email":"user@example.test","plan_tier":"unknown"}),
            json!({"plan_tier":"Ultra"}),
        ] {
            assert_eq!(matched_plan(&event, &key), None);
        }
        for (value, expected) in [
            ("Pro", "Google AI Pro"),
            ("Google AI Ultra", "Google AI Ultra"),
            ("Free", "Free"),
        ] {
            assert_eq!(
                matched_plan(
                    &json!({"email":"user@example.test","plan_tier":value}),
                    &key
                ),
                Some(expected)
            );
        }
    }

    #[test]
    fn plans_are_cached_and_failures_do_not_trigger_immediate_retries() {
        let mut account: vault::VaultAccount = serde_json::from_value(json!({
            "id":"demo","displayName":"demo","digest":"test","credentialsEnc":"mock",
            "email":"demo@example.test","createdAt":1,"updatedAt":1
        }))
        .unwrap();
        let mut queue = PlanQueue::default();
        queue.queue(&account, 1);
        queue.queue(&account, 2);
        assert_eq!(queue.pending.len(), 1);
        queue.pending.clear();
        account.tier_checked_at = Some(1);
        // A timestamp alone is not a cached plan.
        queue.queue(&account, 3);
        assert!(queue.pending.pop_front().is_some());
        account.tier = Some("Free".into());
        queue.queue(&account, DAY);
        assert!(queue.pending.is_empty());
        queue.retry.insert(account.id.clone(), DAY + 100);
        queue.queue(&account, DAY + 1);
        assert!(queue.pending.is_empty());
        queue.allow_manual_retry(&account.id);
        queue.queue(&account, DAY + 2);
        assert!(queue.pending.pop_front().is_some());
        queue.queue(&account, DAY + 100);
        let pending = queue.pending.pop_front().unwrap();
        assert_eq!(pending.id, account.id);
        queue.defer_once(pending, DAY + 101);
        assert!(queue.pending.front().unwrap().retry_at.is_some());
        queue.queue(&account, DAY + 102);
        assert_eq!(queue.pending.len(), 1);
        assert!(queue.pending.front().unwrap().retry_at.is_none());
    }

    #[test]
    fn status_session_never_renews_or_reuses_expiring_logins() {
        let token = json!({"access_token":"example","expiry":"2099-01-01T00:00:00Z","refresh_token":"private"});
        for data in [
            token.clone(),
            json!({"Token":{"access_token":"example","REFRESH_TOKEN":"private","expiry":"2099-01-01T00:00:00Z"}}),
            json!({"token":token,"auth_method":"oauth-personal","refresh_token":"private"}),
        ] {
            let c = cred::parse_native_credential(&data.to_string()).unwrap();
            let short = session(&c, ms()).unwrap();
            assert!(!short.contains("private"));
            assert!(short.contains("example"));
            assert!(session(&c, c.expires_at.unwrap() - 1000).is_none());
        }
    }
}
