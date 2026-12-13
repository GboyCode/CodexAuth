//! Windows profile launcher adapted from CoGravity by Keith Li
//! (https://keithli.com). See src/ui/CoGravity-LICENSE.txt.
//! The shared view reads local conversation metadata and approved text only.
//! Neither view reads or exports OAuth files.
mod workspace;
use crate::{auth::text, engine::Core, store, Result};
use cogravity_core as co;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as V};
use std::{
    env, fs,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Debug)]
struct Space {
    id: Uuid,
    name: String,
    #[serde(default)]
    archived: bool,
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

    pub fn gravity_menu(&self) -> Result<V> {
        let root = self.gravity_root()?;
        if co::resolve_antigravity_exe(None).is_err() {
            return Ok(json!([]));
        }
        let mut items = vec![json!({"id":"primary", "name":self.tr("主账号","Primary")})];
        items.extend(
            load(&root)?
                .into_iter()
                .filter(|s| !s.archived)
                .map(|s| json!({"id":s.id.to_string(),"name":s.name})),
        );
        Ok(json!(items))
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
