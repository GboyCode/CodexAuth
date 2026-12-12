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
        let dir = app_data.join("codexauth-switch/Local Storage/leveldb");
        snapshot(&dir).map(|mut db| read(&mut db))
    })
    .ok()
    .flatten()
    .unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_a_copy_and_skips_incomplete_stores() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("codexauth-switch/Local Storage/leveldb");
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
