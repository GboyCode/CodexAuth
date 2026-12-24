//! Use the same definition of a primary desktop before, during and after a switch.
//! Electron can leave detached crash handlers with the same executable name.
use crate::Result;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
};

const UNVERIFIED: &str = "无法核实 Antigravity 进程，请检查权限或手动退出后重试。";
const MULTIPLE: &str = "多个 Antigravity 进程都拥有窗口，请关闭多余窗口后重试。";
const BACKGROUND: &str = "有多个 Antigravity 后台进程，请打开主窗口后重试。";
const OTHER_INSTALL: &str = "运行中的 Antigravity 与检测到的安装路径不同，请先手动退出。";
const TIMEOUT: &str = "Antigravity 未完全退出，请检查保存提示或手动退出后重试。";

fn path_key(path: &str) -> String {
    let path = path
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase();
    let path = path.trim_end_matches('\\');
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

#[derive(Debug, PartialEq)]
enum Role {
    Primary,
    Separate,
    Helper,
}

fn role(cmd: &[OsString], default_dir: &str) -> Result<Role> {
    let (_, args) = cmd.split_first().ok_or(UNVERIFIED)?;
    let mut args = args.iter();
    let mut profile = None;
    while let Some(arg) = args.next() {
        let arg = arg.to_str().ok_or(UNVERIFIED)?;
        if arg == "--" {
            break;
        }
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        let helper = flag.eq_ignore_ascii_case("--type");
        if !helper && !flag.eq_ignore_ascii_case("--user-data-dir") {
            continue;
        }
        let value = value
            .or_else(|| args.next()?.to_str())
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or(UNVERIFIED)?;
        if helper {
            return Ok(Role::Helper);
        }
        if profile.replace(path_key(value)).is_some() {
            return Err(UNVERIFIED.into());
        }
    }
    match profile {
        Some(dir) if dir.is_empty() => Err(UNVERIFIED.into()),
        Some(dir) if dir != path_key(default_dir) => Ok(Role::Separate),
        _ => Ok(Role::Primary),
    }
}

// Antigravity's Windows agy-node.cmd runs Antigravity.exe with this flag.
// These can be independent processes with neither --type nor a live parent.
fn runs_as_node(env: &[OsString]) -> bool {
    env.iter()
        .any(|s| s.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE=1"))
}

#[derive(Default)]
struct Desktop {
    primary: Vec<u32>,
    separate: Vec<u32>,
    visible: HashSet<u32>,
}

fn has_ancestor(
    pid: u32,
    ancestors: &[u32],
    entries: &HashMap<u32, (u32, String)>,
) -> Result<bool> {
    let mut current = pid;
    let mut seen = HashSet::new();
    while let Some(&(parent, _)) = entries.get(&current) {
        if parent == 0 {
            break;
        }
        if !seen.insert(current) || parent == pid {
            return Err(UNVERIFIED.into());
        }
        if ancestors.contains(&parent) {
            return Ok(true);
        }
        current = parent;
    }
    Ok(false)
}

impl Desktop {
    fn observe(&mut self, pid: u32, role: Role, path: &str, exe: &str) -> Result<()> {
        match role {
            Role::Helper => (),
            Role::Separate => self.separate.push(pid),
            Role::Primary if path_key(path) != path_key(exe) => return Err(OTHER_INSTALL.into()),
            Role::Primary => self.primary.push(pid),
        }
        Ok(())
    }

    fn exclude_node_workers(&mut self, is_node: impl Fn(u32) -> Option<bool>) -> Result<()> {
        let mut primary = Vec::new();
        for &pid in &self.primary {
            // Unreadable metadata cannot establish that a background process
            // is a tray desktop. Never promote it to a shutdown target.
            if self.visible.contains(&pid) || !is_node(pid).ok_or(UNVERIFIED)? {
                primary.push(pid);
            }
        }
        self.primary = primary;
        Ok(())
    }

    fn window_only(&self, pid: u32) -> bool {
        self.visible.contains(&pid) && self.primary.len() > 1
    }

    fn target(&self, entries: &HashMap<u32, (u32, String)>) -> Result<Option<u32>> {
        if self.primary.is_empty() {
            return Ok(None);
        }
        // A desktop may own many windows. Never pick between two owners, or
        // close a launcher just because it is an ancestor of the actual UI.
        let mut owners = self
            .primary
            .iter()
            .copied()
            .filter(|pid| self.visible.contains(pid));
        let primary = if let Some(owner) = owners.next() {
            if owners.next().is_some() {
                return Err(MULTIPLE.into());
            }
            owner
        } else {
            // Tray-only desktops have no visible window. Keep the unique
            // root requirement, following intermediate launchers as well.
            let mut root = None;
            for &pid in &self.primary {
                if !has_ancestor(pid, &self.primary, entries)? && root.replace(pid).is_some() {
                    return Err(BACKGROUND.into());
                }
            }
            root.ok_or(UNVERIFIED)?
        };
        if has_ancestor(primary, &self.separate, entries)? {
            return Err(UNVERIFIED.into());
        }
        for &pid in &self.separate {
            if has_ancestor(pid, &[primary], entries)? {
                return Err(UNVERIFIED.into());
            }
        }
        Ok(Some(primary))
    }
}

// Allow the desktop time to finish exiting. Never send another close request
// to a different instance that appeared while we waited.
fn confirm_exit(mut running: impl FnMut() -> Result<bool>, mut pause: impl FnMut()) -> Result<()> {
    for _ in 0..60 {
        pause();
        if !running()? {
            return Ok(());
        }
    }
    Err(TIMEOUT.into())
}

#[cfg(windows)]
pub(super) use native::{running, stop};

#[cfg(windows)]
mod native {
    use super::*;
    use crate::win_client;
    use std::{path::Path, thread, time::Duration};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows::{
        core::{Owned, BOOL},
        Win32::{
            Foundation::{
                ERROR_INVALID_PARAMETER, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
            },
            System::Threading::{
                OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE,
            },
            UI::WindowsAndMessaging::{
                EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
                PostMessageW, WM_CLOSE,
            },
        },
    };

    struct Candidate {
        pid: u32,
        handle: Owned<HANDLE>,
        windows: Vec<HWND>,
    }

    impl Candidate {
        fn exited(&self) -> Result<bool> {
            match unsafe { WaitForSingleObject(*self.handle, 0) } {
                WAIT_OBJECT_0 => Ok(true),
                WAIT_TIMEOUT => Ok(false),
                _ => Err(UNVERIFIED.into()),
            }
        }
    }

    // EnumWindows is synchronous. Keep window handles only for verified
    // candidates and never read or log the text in their titles.
    unsafe extern "system" fn collect_window(hwnd: HWND, context: LPARAM) -> BOOL {
        let candidates = &mut *(context.0 as *mut Vec<Candidate>);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if let Some(p) = candidates.iter_mut().find(|p| p.pid == pid) {
            if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 {
                p.windows.push(hwnd);
            }
        }
        BOOL(1)
    }

    fn request_close(target: &Candidate) -> Result<()> {
        for &hwnd in &target.windows {
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == target.pid && !target.exited()? && IsWindowVisible(hwnd).as_bool() {
                    PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))
                        .map_err(|_| UNVERIFIED)?;
                }
            }
        }
        Ok(())
    }

    enum Shutdown {
        UniqueTree(Candidate),
        WindowOnly(Candidate),
    }

    fn scan(exe: &Path) -> Result<Option<Shutdown>> {
        let entries = win_client::entries().map_err(|_| UNVERIFIED)?;
        scan_entries(exe, &entries)
    }

    fn scan_entries(exe: &Path, entries: &HashMap<u32, (u32, String)>) -> Result<Option<Shutdown>> {
        let mut candidates = Vec::new();
        for (&pid, (_, name)) in entries {
            if !name.eq_ignore_ascii_case("Antigravity.exe") {
                continue;
            }
            // Keep the handle open across command-line discovery and shutdown.
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
            let handle = match unsafe { OpenProcess(access, false, pid) } {
                Ok(h) => unsafe { Owned::new(h) },
                Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => continue,
                Err(_) => return Err(UNVERIFIED.into()),
            };
            candidates.push(Candidate {
                pid,
                handle,
                windows: Vec::new(),
            });
        }
        if candidates.is_empty() {
            return Ok(None);
        }

        let default_dir = directories::BaseDirs::new()
            .ok_or(UNVERIFIED)?
            .config_dir()
            .join("Antigravity");
        let pids: Vec<_> = candidates.iter().map(|p| Pid::from_u32(p.pid)).collect();
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        unsafe {
            EnumWindows(
                Some(collect_window),
                LPARAM(&mut candidates as *mut _ as isize),
            )
        }
        .map_err(|_| UNVERIFIED)?;
        let mut desktop = Desktop::default();
        for candidate in &candidates {
            if candidate.exited()? {
                continue;
            }
            let cmd = system
                .process(Pid::from_u32(candidate.pid))
                .ok_or(UNVERIFIED)?
                .cmd();
            let role = role(cmd, default_dir.to_str().ok_or(UNVERIFIED)?)?;
            let (image, _) = win_client::inspect(*candidate.handle).ok_or(UNVERIFIED)?;
            desktop.observe(candidate.pid, role, &image, exe.to_str().ok_or(UNVERIFIED)?)?;
            if !candidate.windows.is_empty() {
                desktop.visible.insert(candidate.pid);
            }
        }
        // Only inspect the Node marker on already path-verified, windowless
        // default-profile candidates. Discard the environment after this scan.
        let background: Vec<_> = desktop
            .primary
            .iter()
            .filter(|pid| !desktop.visible.contains(pid))
            .map(|pid| Pid::from_u32(*pid))
            .collect();
        if !background.is_empty() {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&background),
                true,
                ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
            );
            desktop.exclude_node_workers(|pid| {
                system
                    .process(Pid::from_u32(pid))
                    .filter(|p| !p.environ().is_empty())
                    .map(|p| runs_as_node(p.environ()))
            })?;
        }
        let Some(pid) = desktop.target(entries)? else {
            return Ok(None);
        };
        let target = candidates
            .into_iter()
            .find(|p| p.pid == pid)
            .ok_or(UNVERIFIED)?;
        Ok(Some(if desktop.window_only(pid) {
            Shutdown::WindowOnly(target)
        } else {
            Shutdown::UniqueTree(target)
        }))
    }

    #[test]
    fn windows_recognizes_same_image_node_worker_without_closing_any_process() {
        use std::{
            io::{BufRead, BufReader, Write},
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        // Only our two test children are in the supplied snapshot. No real
        // Antigravity process, window, or account is used in this test.
        let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("cmd.exe");
        let spawn = |marker: &str| {
            let mut child = Command::new(&exe)
                .args(["/D", "/Q", "/K", "echo READY"])
                .creation_flags(0x0800_0000)
                .env("ELECTRON_RUN_AS_NODE", marker)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut ready = String::new();
            BufReader::new(child.stdout.as_mut().unwrap())
                .read_line(&mut ready)
                .unwrap();
            assert_eq!(ready.trim(), "READY");
            child
        };
        let mut worker = spawn("1");
        let mut desktop = spawn("0");
        let mut entries = HashMap::from([(worker.id(), (0, "Antigravity.exe".into()))]);
        assert!(scan_entries(&exe, &entries).unwrap().is_none());
        entries.insert(desktop.id(), (0, "Antigravity.exe".into()));
        let Some(Shutdown::UniqueTree(selected)) = scan_entries(&exe, &entries).unwrap() else {
            panic!("expected one desktop");
        };
        assert_eq!(selected.pid, desktop.id());
        for child in [&mut worker, &mut desktop] {
            assert!(child.try_wait().unwrap().is_none());
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"exit 0\r\n")
                .unwrap();
            assert!(child.wait().unwrap().success());
        }
    }

    pub(crate) fn running(exe: &Path) -> Result<bool> {
        Ok(scan(exe)?.is_some())
    }

    pub(crate) fn stop(exe: &Path) -> Result<()> {
        let target = match scan(exe)? {
            None => return Ok(()),
            Some(Shutdown::WindowOnly(target)) => {
                // Never terminate a tree to resolve competing candidates.
                request_close(&target)?;
                target
            }
            Some(Shutdown::UniqueTree(target)) => {
                // Preserve the existing restart path, including tray mode.
                if !target.exited()? {
                    let _ = cogravity_core::stop_space_gracefully(target.pid);
                }
                target
            }
        };
        confirm_exit(
            || Ok(!target.exited()? || running(exe)?),
            || thread::sleep(Duration::from_millis(150)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Program Files\Antigravity\Antigravity.exe";
    const DEFAULT: &str = r"C:\User Data\Roaming\Antigravity";

    fn classify(args: &[&str]) -> Result<Role> {
        let cmd: Vec<_> = std::iter::once(EXE)
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect();
        role(&cmd, DEFAULT)
    }

    #[test]
    fn detached_helpers_are_not_primary_windows() {
        let mut desktop = Desktop::default();
        for (pid, args) in [
            (2, &["--type=crashpad-handler"][..]),
            (3, &["--type", "renderer"]),
            (4, &["--type=utility"]),
        ] {
            desktop
                .observe(pid, classify(args).unwrap(), EXE, EXE)
                .unwrap();
        }
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), None);
        desktop
            .observe(7, classify(&[]).unwrap(), EXE, EXE)
            .unwrap();
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(7));
    }

    #[test]
    fn agy_node_wrapper_is_not_a_desktop_even_after_the_window_exits() {
        let mut desktop = Desktop::default();
        for pid in [8, 10, 12] {
            desktop
                .observe(pid, classify(&["worker.js"]).unwrap(), EXE, EXE)
                .unwrap();
        }
        desktop.visible.insert(10);
        desktop
            .exclude_node_workers(|pid| {
                assert_ne!(pid, 10);
                Some(runs_as_node(&["electron_run_as_node=1".into()]))
            })
            .unwrap();
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(10));
        assert!(!desktop.window_only(10));
        desktop.primary.retain(|&pid| pid != 10);
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), None);
        assert!(!runs_as_node(&[]));
        assert!(!runs_as_node(&[
            "ELECTRON_RUN_AS_NODE=0".into(),
            "OTHER=ELECTRON_RUN_AS_NODE=1".into()
        ]));
    }

    #[test]
    fn only_the_visible_default_owner_can_receive_close_with_other_candidates() {
        let mut desktop = Desktop::default();
        desktop.observe(1, Role::Primary, EXE, EXE).unwrap();
        desktop.observe(2, Role::Primary, EXE, EXE).unwrap();
        desktop.observe(3, Role::Separate, EXE, EXE).unwrap();
        desktop.visible.extend([2, 3]);
        desktop.exclude_node_workers(|_| Some(false)).unwrap();
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(2));
        assert!(desktop.window_only(2));
        // A surviving unknown background process still blocks activation.
        desktop.primary.retain(|&pid| pid != 2);
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(1));
        assert!(confirm_exit(|| Ok(desktop.target(&HashMap::new())?.is_some()), || {}).is_err());
    }

    #[test]
    fn unreadable_worker_metadata_cannot_authorize_a_tree_shutdown() {
        let mut desktop = Desktop::default();
        desktop.observe(1, Role::Primary, EXE, EXE).unwrap();
        desktop.observe(2, Role::Primary, EXE, EXE).unwrap();
        assert!(desktop
            .exclude_node_workers(|pid| (pid == 1).then_some(true))
            .is_err());
        assert_eq!(desktop.primary, [1, 2]);
    }

    #[test]
    fn two_owners_or_two_unverified_background_roots_remain_ambiguous() {
        let mut desktop = Desktop::default();
        for pid in [1, 2] {
            desktop.observe(pid, Role::Primary, EXE, EXE).unwrap();
        }
        assert_eq!(
            desktop.target(&HashMap::new()).unwrap_err().message,
            BACKGROUND
        );
        desktop.visible.extend([1, 2]);
        assert_eq!(
            desktop.target(&HashMap::new()).unwrap_err().message,
            MULTIPLE
        );
    }

    #[test]
    fn indirect_children_do_not_create_roots_or_bypass_profile_protection() {
        let mut desktop = Desktop::default();
        desktop.observe(1, Role::Primary, EXE, EXE).unwrap();
        desktop.observe(3, Role::Primary, EXE, EXE).unwrap();
        let chain = HashMap::from([(3, (2, EXE.into())), (2, (1, "cmd.exe".into()))]);
        assert_eq!(desktop.target(&chain).unwrap(), Some(1));
        desktop.visible.insert(3);
        assert_eq!(desktop.target(&chain).unwrap(), Some(3));
        assert!(desktop.window_only(3));
        desktop.primary.retain(|&pid| pid != 1);
        desktop.separate.push(1);
        assert!(desktop.target(&chain).is_err());
    }

    #[test]
    fn default_directory_and_image_paths_are_normalized() {
        let mut desktop = Desktop::default();
        let args = [r#"--user-data-dir="C:/User Data/Roaming/ANTIGRAVITY/""#];
        desktop
            .observe(
                1,
                classify(&args).unwrap(),
                r"\\?\C:\Program Files\Antigravity\antigravity.exe",
                EXE,
            )
            .unwrap();
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(1));
        assert_eq!(
            classify(&["--user-data-dir", DEFAULT]).unwrap(),
            Role::Primary
        );
    }

    #[test]
    fn separate_profiles_are_never_shutdown_targets() {
        let mut desktop = Desktop::default();
        for (pid, args) in [
            (2, &["--user-data-dir", r"D:\Space One\user-data"][..]),
            (3, &[r"--user-data-dir=D:\Space2"]),
        ] {
            desktop
                .observe(pid, classify(args).unwrap(), EXE, EXE)
                .unwrap();
        }
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), None);
        desktop.observe(1, Role::Primary, EXE, EXE).unwrap();
        assert_eq!(desktop.target(&HashMap::new()).unwrap(), Some(1));
        let nested = HashMap::from([(2, (9, EXE.into())), (9, (1, "shell.exe".into()))]);
        assert!(desktop.target(&nested).is_err());
    }

    #[test]
    fn ambiguous_or_unreadable_processes_block_switching() {
        assert!(role(&[], DEFAULT).is_err());
        assert!(classify(&["--user-data-dir"]).is_err());
        assert!(classify(&["--user-data-dir=a", "--user-data-dir=b"]).is_err());
        assert!(classify(&["--type="]).is_err());
        let mut desktop = Desktop::default();
        assert!(desktop
            .observe(2, Role::Primary, r"D:\Other\Antigravity.exe", EXE)
            .is_err());
        desktop.observe(1, Role::Primary, EXE, EXE).unwrap();
        desktop.observe(2, Role::Primary, EXE, EXE).unwrap();
        assert!(desktop.target(&HashMap::new()).is_err());
        let child = HashMap::from([(2, (1, EXE.into()))]);
        assert_eq!(desktop.target(&child).unwrap(), Some(1));
        let cycle = HashMap::from([(2, (1, EXE.into())), (1, (2, EXE.into()))]);
        assert!(desktop.target(&cycle).is_err());
    }

    #[test]
    fn delayed_exit_is_rechecked_but_timeout_and_scan_failures_block_switching() {
        let mut scans = [true, true, false].into_iter();
        confirm_exit(|| Ok(scans.next().unwrap()), || {}).unwrap();
        assert!(confirm_exit(|| Ok(true), || {}).is_err());
        assert!(confirm_exit(|| Err(UNVERIFIED.into()), || {}).is_err());
    }
}
