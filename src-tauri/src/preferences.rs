// Electron stored just these UI preferences under the file:// origin.
// LevelDB recovery can write to a database on open, so use a memory-only copy.
use rusty_leveldb::{in_memory, DB};
use serde_json::{json, Value};
use std::{fs, io::Read, path::Path};

const HIDE: &str = "codexauth.overview.hideEmails";
const OPACITY: &str = "codex-auth-widget-opacity";
const DB_NAME: &str = "preferences";

fn snapshot(dir: &Path) -> Option<DB> {
    let mut options = in_memory();
    options.create_if_missing = false;
    options.paranoid_checks = true;
    let mut remaining = 32 * 1024 * 1024;
    let mut count = 0;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if name != "CURRENT"
            && !name.strip_prefix("MANIFEST-").is_some_and(numeric)
            && !name
                .split_once('.')
                .is_some_and(|(n, ext)| numeric(n) && matches!(ext, "log" | "ldb" | "sst"))
        {
            continue;
        }
        count += 1;
        if count > 512 || !entry.file_type().ok()?.is_file() {
            return None;
        }
        let mut input = fs::File::open(entry.path()).ok()?.take(remaining + 1);
        let mut output = options
            .env
            .open_writable_file(&Path::new(DB_NAME).join(name))
            .ok()?;
        remaining = remaining.checked_sub(std::io::copy(&mut input, &mut output).ok()?)?;
    }
    DB::open(DB_NAME, options).ok()
}

fn read(db: &mut DB) -> Value {
    let mut prefs = json!({});
    for key in [HIDE, OPACITY] {
        let Some(bytes) = db.get(format!("_file://\0\x01{key}").as_bytes()) else {
            continue;
        };
        // Chromium stores ASCII preferences as tagged Latin-1 or little-endian UTF-16.
        let value = match &bytes[..] {
            [1, s @ ..] if s.len() <= 5 => s.to_vec(),
            [0, s @ ..]
                if s.len() <= 10
                    && s.len() % 2 == 0
                    && s.as_chunks::<2>().0.iter().all(|c| c[1] == 0) =>
            {
                s.iter().step_by(2).copied().collect()
            }
            _ => continue,
        };
        let Ok(s) = std::str::from_utf8(&value) else {
            continue;
        };
        if key == HIDE && matches!(s, "true" | "false") {
            prefs[key] = json!(s);
        } else if key == OPACITY {
            if let Ok(n @ 0..=100) = s.parse::<u8>() {
                prefs[key] = json!(n.to_string());
            }
        }
    }
    prefs
}

pub fn legacy(app_data: &Path) -> Value {
    std::panic::catch_unwind(|| {
        ["coding-auth", "codexauth-switch"]
            .into_iter()
            .find_map(|folder| {
                let dir = app_data.join(folder).join("Local Storage/leveldb");
                snapshot(&dir).map(|mut db| read(&mut db))
            })
    })
    .ok()
    .flatten()
    .unwrap_or_else(|| json!({}))
}

#[cfg(any(windows, test))]
impl crate::engine::Core {
    // Apply only an explicit installer selection. Reuse the settings transaction
    // after credential validation and switch recovery, before the first tray/menu.
    fn set_setup_language(&mut self, value: &str) -> crate::Result<()> {
        if matches!(value, "zh-CN" | "en") && self.store.setting("language") != value {
            self.update_settings(json!({"language": value}))?;
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn apply_setup_language(&mut self) -> crate::Result<()> {
        use winreg::{
            enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
            RegKey,
        };
        let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            r"Software\local.codingauth.desktop\Setup",
            KEY_QUERY_VALUE | KEY_SET_VALUE,
        ) else {
            return Ok(());
        };
        if let Ok(lang) = key.get_value::<String, _>("PendingLanguage") {
            self.set_setup_language(&lang)?;
            key.delete_value("PendingLanguage")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_language_preserves_accounts_and_other_settings() {
        use crate::engine::{Core, Profile};
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile {
            home: temp.path().join("home"),
            app_data: temp.path().join("app"),
            isolated: true,
            verify: false,
            vault: None,
        };
        let mut core = Core::new(
            None,
            profile,
            std::sync::mpsc::channel().0,
            Default::default(),
        );
        std::fs::create_dir_all(&core.store.root).unwrap();
        core.store.index = json!({"version":1,"activeAccountId":"one","accounts":[{"id":"one","displayName":"Saved"}],
            "settings":{"language":"zh-CN","autoSwitchOnLimit":true,"autoSwitchEnabledAt":123}});
        for lang in ["en", "invalid", "zh-CN"] {
            let mut expected = core.store.index.clone();
            if lang != "invalid" {
                expected["settings"]["language"] = json!(lang);
            }
            core.set_setup_language(lang).unwrap();
            let disk = fs::read(core.store.root.join("accounts.json")).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&disk).unwrap(), expected);
        }
    }

    #[test]
    fn opens_only_a_copy_and_skips_incomplete_stores() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("coding-auth/Local Storage/leveldb");
        fs::create_dir_all(&dir).unwrap();
        let options = in_memory();
        let root = Path::new(DB_NAME);
        let mut db = DB::open(root, options.clone()).unwrap();
        db.put(b"_file://\0\x01codexauth.overview.hideEmails", b"\x01true")
            .unwrap();
        db.close().unwrap();
        for file in options.env.children(root).unwrap() {
            let mut bytes = Vec::new();
            options
                .env
                .open_sequential_file(&root.join(&file))
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            fs::write(dir.join(file), bytes).unwrap();
        }
        let files = || {
            fs::read_dir(&dir)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name(), fs::read(e.path()).unwrap())
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let original = files();
        assert_eq!(legacy(tmp.path()), json!({HIDE:"true"}));
        assert_eq!(files(), original);
        fs::remove_file(dir.join("CURRENT")).unwrap();
        assert_eq!(legacy(tmp.path()), json!({}));
    }

    #[test]
    fn imports_only_valid_preferences_and_respects_deletions() {
        let mut db = DB::open(DB_NAME, in_memory()).unwrap();
        let hide = format!("_file://\0\x01{HIDE}");
        let opacity = format!("_file://\0\x01{OPACITY}");
        db.put(hide.as_bytes(), b"\x01true").unwrap();
        db.put(opacity.as_bytes(), b"\x007\x008\x00").unwrap();
        db.put(b"_file://\0\x01other", b"\x01true").unwrap();
        assert_eq!(read(&mut db), json!({HIDE:"true", OPACITY:"78"}));
        db.put(hide.as_bytes(), b"\x01invalid").unwrap();
        db.put(opacity.as_bytes(), b"\x01101").unwrap();
        assert_eq!(read(&mut db), json!({}));
        db.put(hide.as_bytes(), b"\x01false").unwrap();
        db.put(opacity.as_bytes(), b"\x010").unwrap();
        assert_eq!(read(&mut db), json!({HIDE:"false", OPACITY:"0"}));
        db.delete(hide.as_bytes()).unwrap();
        assert_eq!(read(&mut db), json!({OPACITY:"0"}));
    }
}
