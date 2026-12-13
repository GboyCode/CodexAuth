//! Manual, read-only handoff between local Antigravity App windows.
//! A conversation stays in its original profile. A handoff is plain text for
//! review, never a copied database, login, permission grant or server request.
use super::{load, Space};
use crate::{auth::text, data, engine::Core, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value as V};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
use uuid::Uuid;

const UNAVAILABLE: &str = "对话索引暂不可用，请稍后刷新。";
const MAX_CONTEXT: usize = 16_000;
const MAX_LOG: u64 = 4 * 1024 * 1024;

fn local_path_optional(base: &Path, parts: &[&str]) -> Result<Option<PathBuf>> {
    let mut path = base.to_path_buf();
    for part in parts {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("无法读取重定向的工作区目录。".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(path))
}

fn local_path(base: &Path, parts: &[&str]) -> Result<PathBuf> {
    local_path_optional(base, parts)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "missing local workspace path").into()
    })
}

fn profile(root: &Path, home: &Path, spaces: &[Space], id: &str) -> Result<Option<PathBuf>> {
    if id == "primary" {
        return local_path_optional(home, &[".gemini", "antigravity"]);
    }
    let s = spaces
        .iter()
        .find(|s| !s.archived && s.id.to_string() == id)
        .ok_or("找不到该账号。")?;
    local_path_optional(root, &[&s.id.to_string(), "home", ".gemini", "antigravity"])
}

fn index(dir: &Path) -> Result<Connection> {
    let db = local_path(dir, &["conversation_summaries.db"])?;
    // A read-only WAL connection can otherwise create the shared-memory file.
    // Only use live WAL when both sidecars exist. Closed databases need no sidecars.
    let wal = dir.join("conversation_summaries.db-wal");
    if wal.try_exists()? {
        local_path(dir, &["conversation_summaries.db-wal"])?;
        local_path(dir, &["conversation_summaries.db-shm"]).map_err(|_| UNAVAILABLE)?;
        return data::readonly(&db);
    }
    let mut uri = tauri::Url::from_file_path(&db).map_err(|_| UNAVAILABLE)?;
    uri.set_query(Some("mode=ro&immutable=1"));
    let conn = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(500))?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    if wal.try_exists()? {
        return Err(UNAVAILABLE.into());
    }
    Ok(conn)
}

fn folders(uris: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(uris)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| {
            let url = tauri::Url::parse(&s).ok()?;
            if url.scheme() != "file" || url.host().is_some() {
                return None;
            }
            // Antigravity on Windows encodes the drive colon in file URIs.
            let mut path = url.to_file_path().ok().or_else(|| {
                let v = url.as_str().replacen("%3A", ":", 1).replacen("%3a", ":", 1);
                tauri::Url::parse(&v).ok()?.to_file_path().ok()
            })?;
            if !path.is_absolute() {
                return None;
            }
            if let Ok(v) = path.strip_prefix(r"\\?\") {
                path = v.to_owned();
            }
            Some(path.to_string_lossy().into_owned())
        })
        .take(12)
        .collect()
}

fn threads(dir: &Path, only: Option<&str>) -> Result<Vec<V>> {
    if !dir.join("conversation_summaries.db").try_exists()? {
        return Ok(vec![]);
    }
    let conn = index(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT conversation_id, substr(title,1,180), workspace_uris, last_modified_time,
                status, not_fully_idle, step_count, killed
           FROM conversation_summaries
          WHERE COALESCE(parent_conversation_id,'')='' AND (?1 IS NULL OR conversation_id=?1)
          ORDER BY last_modified_time DESC LIMIT 500",
        )
        .map_err(|_| UNAVAILABLE)?;
    let rows=stmt.query_map([only], |row| {
        let id:String=row.get(0)?;
        let title=row.get::<_,Option<String>>(1)?.unwrap_or_default();
        let paths=folders(&row.get::<_,Option<String>>(2)?.unwrap_or_default());
        let updated=row.get::<_,Option<String>>(3)?;
        let idle=row.get::<_,Option<String>>(4)?.as_deref()==Some("CASCADE_RUN_STATUS_IDLE")
            && !row.get::<_,Option<bool>>(5)?.unwrap_or(true) && !row.get::<_,Option<bool>>(7)?.unwrap_or(false);
        let steps=row.get::<_,Option<i64>>(6)?.unwrap_or(0);
        Ok(json!({"id":id,"title":title,"folders":paths,"updated":updated,"idle":idle,"steps":steps}))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn visible_message(row: &V) -> Option<(&'static str, &str)> {
    if row["status"] != "DONE" {
        return None;
    }
    let content = row["content"].as_str()?.trim();
    let (role, body) = match (text(&row["source"]), text(&row["type"])) {
        ("USER_EXPLICIT", "USER_INPUT") => (
            "user",
            content
                .strip_prefix("<USER_REQUEST>")?
                .split_once("</USER_REQUEST>")?
                .0
                .trim(),
        ),
        ("MODEL", "PLANNER_RESPONSE") => ("assistant", content),
        _ => return None,
    };
    (!body.is_empty()).then_some((role, body))
}

fn preview(dir: &Path, id: &str) -> Result<V> {
    let key = Uuid::parse_str(id).map_err(|_| "无效的对话编号。")?;
    if key.to_string() != id {
        return Err("无效的对话编号。".into());
    }
    let thread = threads(dir, Some(id))?.pop().ok_or("未找到原对话。")?;
    if thread["idle"] != true {
        return Err("请先等待原对话停止运行。".into());
    }
    let path = local_path(
        dir,
        &["brain", id, ".system_generated", "logs", "transcript.jsonl"],
    )
    .map_err(|_| "这条对话没有可用的本地文本记录。")?;
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut truncated = len > MAX_LOG;
    f.seek(SeekFrom::Start(len.saturating_sub(MAX_LOG)))?;
    let mut reader = BufReader::new(f.take(MAX_LOG));
    if truncated {
        reader.skip_until(b'\n')?;
    }
    let mut result = VecDeque::new();
    let mut size = 0;
    let mut masked = false;
    static SENSITIVE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)(?:bearer\s+\S+|(?:password|token|api[_-]?key|secret|密码|密钥|令牌)\b[^\r\n]{0,5}[:=：]|sk-[a-z0-9_-]{12,}|AIza[\w-]{20,}|-----BEGIN [\w ]*PRIVATE KEY-----|eyJ[\w-]{8,}\.[\w-]+\.)"
    ).unwrap()
    });
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let row: V = serde_json::from_str(&line)?;
        let Some((role, body)) = visible_message(&row) else {
            continue;
        };
        let body = if SENSITIVE.is_match(body) {
            masked = true;
            "[Sensitive message omitted]"
        } else {
            body
        };
        let mut msg = body.chars().take(MAX_CONTEXT).collect::<String>();
        let n = msg.chars().count();
        if msg.len() < body.len() {
            truncated = true;
            msg.push('…');
        }
        size += n;
        result.push_back((n, json!({"role":role,"text":msg})));
        while size > MAX_CONTEXT || result.len() > 32 {
            if let Some((n, _)) = result.pop_front() {
                size -= n;
                truncated = true;
            }
        }
    }
    if result.is_empty() {
        return Err("这条对话没有可用的本地文本记录。".into());
    }
    let messages = result.into_iter().map(|(_, m)| m).collect::<Vec<_>>();
    Ok(json!({"thread":thread,"messages":messages,"truncated":truncated,"masked":masked}))
}

impl Core {
    pub fn shared_workspace(&self, op: &str, args: &V) -> Result<V> {
        let root = self.gravity_root()?;
        let home = std::env::home_dir().ok_or(UNAVAILABLE)?;
        let dir = profile(&root, &home, &load(&root)?, text(&args[0]))?;
        match op {
            "gravity:threads" => match dir {
                Some(dir) => Ok(V::Array(threads(&dir, None)?)),
                None => Ok(V::Array(vec![])),
            },
            "gravity:preview" => {
                let dir = dir.ok_or("未找到原对话。")?;
                preview(&dir, text(&args[1]))
            }
            _ => Err("操作无效。".into()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity::edit;
    use std::io::Write;
    #[test]
    fn preview_is_scoped_and_never_moves_the_source_thread() {
        let base = tempfile::tempdir().unwrap();
        let mut accounts = Vec::new();
        let b = edit(&mut accounts, "gravity:create", "", "Test B").unwrap();
        let home = base.path().join("tester");
        let root = base.path().join("profiles");
        let a = home.join(".gemini/antigravity");
        let bd = root.join(&b).join("home/.gemini/antigravity");
        fs::create_dir_all(&bd).unwrap();
        let id = Uuid::new_v4().to_string();
        let logs = a.join("brain").join(&id).join(".system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        let mut file = File::create(logs.join("transcript.jsonl")).unwrap();
        for r in [
            json!({"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>Carry on</USER_REQUEST><ADDITIONAL_METADATA>hidden</ADDITIONAL_METADATA>"}),
            json!({"source":"TOOL","type":"COMMAND","status":"DONE","content":"hidden"}),
            json!({"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Ready","thinking":"hidden"}),
            json!({"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>api_key=hidden</USER_REQUEST>"}),
        ] {
            writeln!(file, "{r}").unwrap();
        }
        drop(file);
        let db = a.join("conversation_summaries.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, project_id TEXT, parent_conversation_id TEXT, title TEXT, workspace_uris TEXT, last_modified_time TEXT, status TEXT, not_fully_idle INTEGER, step_count INTEGER, killed INTEGER)").unwrap();
        conn.execute("INSERT INTO conversation_summaries VALUES (?1,'p','','Test',?2,'2026-12-13','CASCADE_RUN_STATUS_IDLE',0,4,0)",[&id,r#"["file:///e%3A/Test%20Project"]"#]).unwrap();
        drop(conn);
        let before = fs::read(&db).unwrap();
        let c_id = edit(&mut accounts, "gravity:create", "", "Unlaunched C").unwrap();
        let primary = profile(&root, &home, &accounts, "primary")
            .unwrap()
            .unwrap();
        let other = profile(&root, &home, &accounts, &b).unwrap().unwrap();
        assert_eq!(profile(&root, &home, &accounts, &c_id).unwrap(), None);
        let v = preview(&primary, &id).unwrap();
        assert_eq!(v["thread"]["folders"][0], r"e:\Test Project");
        assert_eq!(v["messages"][0]["text"], "Carry on");
        assert_eq!(v["messages"][1]["text"], "Ready");
        assert!(!v.to_string().contains("hidden"));
        assert_eq!(v["masked"], true);
        assert!(preview(&primary, "..").is_err());
        assert!(profile(&root, &home, &accounts, "..").is_err());
        assert!(threads(&other, None).unwrap().is_empty());
        assert!(!other.join("conversation_summaries.db").exists());
        assert_eq!(before, fs::read(&db).unwrap());
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode=WAL; UPDATE conversation_summaries SET not_fully_idle=1;",
        )
        .unwrap();
        assert_eq!(threads(&primary, None).unwrap()[0]["idle"], false);
        assert!(preview(&primary, &id).is_err());
        edit(&mut accounts, "gravity:archive", &b, "").unwrap();
        assert!(profile(&root, &home, &accounts, &b).is_err());
    }

    #[test]
    #[ignore = "only run with a designated synthetic lab conversation"]
    fn existing_lab() {
        let d = std::env::home_dir().unwrap().join(".gemini/antigravity");
        let id = std::env::var("CODING_AUTH_TEST_THREAD").unwrap();
        let row = threads(&d, Some(&id)).unwrap().pop().unwrap();
        assert!(row["folders"][0]
            .as_str()
            .unwrap()
            .ends_with("CA-Resume-Lab"));
        let data = preview(&d, &id).unwrap();
        assert_eq!(data["messages"].as_array().unwrap().len(), 2);
        assert_eq!(data["messages"][1]["text"], "已就绪");
        assert!(!data.to_string().contains("ADDITIONAL_METADATA"));
        println!("Test messages {}", data["messages"]);
    }
}
