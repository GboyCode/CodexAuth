// WinRT package discovery and Win32 process control run on the native worker.
use crate::{
    engine::Core,
    win_process::{plan, Plan, Process},
    Result,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{Owned, BOOL, HSTRING, PCWSTR, PWSTR},
    Management::Deployment::PackageManager,
    Win32::{
        Foundation::{
            ERROR_NO_MORE_FILES, FILETIME, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT,
            WPARAM,
        },
        System::{
            Com::CoTaskMemFree,
            Diagnostics::ToolHelp::*,
            Threading::*,
            WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        },
        UI::{
            Shell::{
                BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem,
                SHGetKnownFolderItem, ShellExecuteW, KF_FLAG_DEFAULT, SIGDN_PARENTRELATIVEPARSING,
            },
            WindowsAndMessaging::*,
        },
    },
};
const CHANGED: &str = "Codex 进程已变化或无法核实，请关闭后重试。";
const STOP_FAILED: &str = "Codex 未能完全退出，已停止切换。";
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}
#[derive(Default)]
struct Package {
    root: String,
    app_id: String,
    version: [u16; 4],
}
fn package() -> Option<Package> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let _apartment = Apartment;
    let packages = PackageManager::new()
        .ok()?
        .FindPackagesByUserSecurityId(&HSTRING::new())
        .ok()?;
    packages
        .into_iter()
        .filter_map(|p| {
            let id = p.Id().ok()?;
            if !id
                .Name()
                .ok()?
                .to_string()
                .eq_ignore_ascii_case("OpenAI.Codex")
            {
                return None;
            }
            let v = id.Version().ok()?;
            Some(Package {
                root: p.InstalledPath().ok()?.to_string(),
                app_id: format!("{}!App", id.FamilyName().ok()?),
                version: [v.Major, v.Minor, v.Build, v.Revision],
            })
        })
        .max_by_key(|p| p.version)
}
pub fn version() -> Option<String> {
    package().map(|p| p.version.map(|v| v.to_string()).join("."))
}
fn launch(target: &str) -> bool {
    let path = HSTRING::from(target);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
        .0 as usize
            > 32
    }
}
fn app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
// Match a registered application ID when package metadata is unavailable.
fn registered_app() -> Option<String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let _apartment = Apartment;
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) }.ok()?;
    let apps: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems) }.ok()?;
    loop {
        let mut item = [None];
        unsafe { apps.Next(&mut item, None) }.ok()?;
        let entry = item[0].take()?;
        let Ok(name) = (unsafe { entry.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) }) else {
            continue;
        };
        // Shell allocates each display name using the COM task allocator.
        let value = unsafe { name.to_string() };
        unsafe { CoTaskMemFree(Some(name.0.cast())) };
        if let Ok(id) = value {
            if super::win_process::is_codex_app_id(&id) {
                return Some(id);
            }
        }
    }
}
pub fn start() -> Result<()> {
    // The current Store desktop can be registered as ChatGPT.exe with no
    // Codex.exe alias. Prefer its verified application ID over a CLI alias.
    if let Some(app_id) = package().map(|p| p.app_id).or_else(registered_app) {
        if launch(&format!(r"shell:AppsFolder\{app_id}")) {
            return Ok(());
        }
    }
    if let Some(dir) = app_data() {
        let alias = dir.join(r"Microsoft\WindowsApps\Codex.exe");
        if alias.exists() && launch(&alias.to_string_lossy()) {
            return Ok(());
        }
    }
    Err("未找到 Codex 桌面版，请检查安装或应用执行别名。".into())
}

pub(crate) fn inspect(handle: HANDLE) -> Option<(String, u64)> {
    let mut path = vec![0u16; 32768];
    let mut size = path.len() as u32;
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
        GetProcessTimes(handle, &mut start, &mut end, &mut kernel, &mut user).ok()?;
    }
    Some((
        String::from_utf16(&path[..size as usize]).ok()?,
        ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64,
    ))
}
pub(crate) fn entries() -> Result<HashMap<u32, (u32, String)>> {
    let snap = unsafe {
        Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|_| CHANGED)?)
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe { Process32FirstW(*snap, &mut entry) }.map_err(|_| CHANGED)?;
    let mut entries = HashMap::new();
    loop {
        let pid = entry.th32ProcessID;
        let n = entry
            .szExeFile
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..n]);
        entries.insert(pid, (entry.th32ParentProcessID, name));
        match unsafe { Process32NextW(*snap, &mut entry) } {
            Ok(()) => (),
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(_) => return Err(CHANGED.into()),
        }
    }
    Ok(entries)
}
pub fn legacy_running() -> Result<bool> {
    Ok(entries()?
        .values()
        .any(|(_, name)| name.eq_ignore_ascii_case("CodexAuth Switch.exe")))
}
fn snapshot() -> Result<Vec<Process>> {
    let entries = entries()?;
    // Query identity only for potential writers and their ancestors.
    let mut seen = std::collections::HashSet::new();
    let mut all = vec![];
    for (&id, (_, exe)) in &entries {
        if !exe.eq_ignore_ascii_case("codex.exe") && !exe.eq_ignore_ascii_case("chatgpt.exe") {
            continue;
        }
        let mut pid = id;
        while pid != 0 && seen.insert(pid) {
            let Some(&(parent, ref name)) = entries.get(&pid) else {
                break;
            };
            let (path, created) = unsafe {
                OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                    .ok()
                    .map(|h| Owned::new(h))
            }
            .and_then(|h| inspect(*h))
            .unwrap_or_default();
            if created != 0
                && !Path::new(&path)
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            {
                return Err(CHANGED.into());
            }
            all.push(Process {
                pid,
                parent,
                name: name.clone(),
                path,
                created,
            });
            pid = parent;
        }
    }
    Ok(all)
}
pub fn busy() -> Result<bool> {
    Ok(snapshot()?.iter().any(Process::writer))
}
fn scan() -> Result<Plan> {
    let root = package().unwrap_or_default().root;
    let local = app_data()
        .map(|p| p.join("OpenAI").join("Codex"))
        .unwrap_or_default();
    // MSIX can register a junction on C: while QueryFullProcessImageNameW
    // reports the physical installation on another drive. Only trust aliases
    // resolved from this user's registered OpenAI.Codex package.
    let physical = if root.is_empty() {
        None
    } else {
        std::fs::canonicalize(&root).ok()
    };
    let mut roots = vec![root.as_str()];
    if let Some(path) = physical.as_deref().and_then(Path::to_str) {
        roots.push(path);
    }
    Ok(plan(&snapshot()?, &roots, &local.to_string_lossy()))
}

pub(crate) const EXTERNAL: &str =
    "检测到独立的 Codex 命令行或无法核实的进程。请先退出该进程，桌面端会由程序自动关闭。";

pub fn check_restart() -> Result<()> {
    let plan = scan()?;
    if !plan.conflicts.is_empty() {
        return Err(crate::Fail::new("RECOVERY_WAIT", EXTERNAL));
    }
    if plan.desktop.is_empty() {
        return Err(crate::Fail::new(
            "RECOVERY_WAIT",
            "正在等待 Codex 桌面端就绪。",
        ));
    }
    Ok(())
}

struct Target {
    pid: u32,
    handle: Owned<HANDLE>,
}
impl Target {
    fn open(p: &Process) -> Result<Self> {
        let handle = unsafe {
            Owned::new(
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                    false,
                    p.pid,
                )
                .map_err(|_| CHANGED)?,
            )
        };
        let (path, created) = inspect(*handle).ok_or(CHANGED)?;
        if created != p.created || !path.eq_ignore_ascii_case(&p.path) || created == 0 {
            return Err(CHANGED.into());
        }
        Ok(Self { pid: p.pid, handle })
    }
    fn exited(&self, timeout: u32) -> Result<bool> {
        match unsafe { WaitForSingleObject(*self.handle, timeout) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(STOP_FAILED.into()),
        }
    }
}
// EnumWindows is synchronous. The callback borrows the targets for this call only.
unsafe extern "system" fn close_window(hwnd: HWND, context: LPARAM) -> BOOL {
    let targets = &*(context.0 as *const Vec<Target>);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if IsWindowVisible(hwnd).as_bool()
        && targets
            .iter()
            .any(|p| p.pid == pid && matches!(p.exited(0), Ok(false)))
    {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    BOOL(1)
}
fn remaining(deadline: Instant) -> u32 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u32
}
fn stop(items: &[Process], graceful: bool) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    // Validate the complete set before closing any process. Termination and
    // waiting use those same handles even if Windows later reuses a PID.
    let targets = items.iter().map(Target::open).collect::<Result<Vec<_>>>()?;
    if graceful {
        unsafe { EnumWindows(Some(close_window), LPARAM(&targets as *const _ as isize)) }
            .map_err(|_| STOP_FAILED)?;
        let deadline = Instant::now() + Duration::from_millis(1200);
        for t in &targets {
            t.exited(remaining(deadline))?;
        }
    }
    for t in &targets {
        if !t.exited(0)? && unsafe { TerminateProcess(*t.handle, 1) }.is_err() && !t.exited(0)? {
            return Err(STOP_FAILED.into());
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    for t in &targets {
        if !t.exited(remaining(deadline))? {
            return Err(STOP_FAILED.into());
        }
    }
    Ok(())
}
pub fn stop_client(core: &Core, interactive: bool) -> Result<bool> {
    let first = scan()?;
    if !first.conflicts.is_empty() {
        if !interactive
            || !first
                .conflicts
                .iter()
                .all(|p| p.can_confirm() && Path::new(&p.path).is_absolute())
        {
            return Err(crate::Fail::new("RECOVERY_WAIT", EXTERNAL));
        }
        let detail = first
            .conflicts
            .iter()
            .map(|p| format!("PID {} · {}", p.pid, p.path))
            .collect::<Vec<_>>()
            .join("\n");
        if !core.confirm(
            "结束这些进程会中断它们正在执行的任务。",
            &detail,
            "结束进程并切换",
        )? {
            return Ok(false);
        }
        stop(&first.conflicts, false)?;
    }
    let fresh = scan()?;
    if !fresh.conflicts.is_empty() {
        return Err(crate::Fail::new("RECOVERY_WAIT", EXTERNAL));
    }
    if fresh.desktop.iter().any(|p| !first.desktop.contains(p)) {
        return Err(crate::Fail::new("RECOVERY_WAIT", CHANGED));
    }
    stop(&fresh.desktop, true)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use std::process::{Command, Stdio};

    // Exercise the real Win32 close path only against a private child of
    // this test binary. Never discover or close the user's desktop processes.
    #[test]
    fn stop_verifies_creation_time_and_waits_for_our_child_to_exit() {
        const CHILD: &str = "CAPYSWITCH_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            std::thread::sleep(Duration::from_secs(15));
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "win_client::tests::stop_verifies_creation_time_and_waits_for_our_child_to_exit",
            ])
            .env(CHILD, "1")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (path, created) = inspect(HANDLE(child.as_raw_handle())).unwrap();
        let mut target = Process {
            pid: child.id(),
            parent: std::process::id(),
            name: "test-child.exe".into(),
            path,
            created: created + 1,
        };
        assert!(stop(&[target.clone()], true).is_err());
        assert!(child.try_wait().unwrap().is_none());
        target.created = created;
        stop(&[target], true).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}
