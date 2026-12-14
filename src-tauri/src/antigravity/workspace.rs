//! Read-only default-workspace index for the optional workspace build.
use crate::{data, engine::Core, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value as V};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

const UNAVAILABLE: &str = "对话索引暂不可用，请稍后刷新。";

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

fn threads(dir: &Path) -> Result<Vec<V>> {
    if !dir.join("conversation_summaries.db").try_exists()? {
        return Ok(vec![]);
    }
    let conn = index(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT conversation_id, substr(title,1,180), workspace_uris, last_modified_time,
                status, not_fully_idle, step_count, killed
           FROM conversation_summaries
          WHERE COALESCE(parent_conversation_id,'')=''
          ORDER BY last_modified_time DESC LIMIT 500",
        )
        .map_err(|_| UNAVAILABLE)?;
    let rows=stmt.query_map([], |row| {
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

impl Core {
    pub fn workspace_only(&self, op: &str, id: &str) -> Result<V> {
        match (op, id) {
            ("gravity:list", _) => {
                self.gravity_root()?;
                Ok(json!({"installed": Self::resolve_gravity_exe().is_some(),
                    "accounts": [{"id":"primary", "name":self.tr("共享工作区", "Shared workspace"),
                        "email":super::label(&self.store.profile.app_data.join("Antigravity"))}]}))
            }
            ("gravity:threads", "primary") => {
                self.gravity_root()?;
                let home = self.gravity_home()?;
                let dir = local_path_optional(&home, &[".gemini", "antigravity"])?;
                Ok(V::Array(match dir {
                    Some(dir) => threads(&dir)?,
                    None => vec![],
                }))
            }
            ("gravity:open", "primary") => self.open_gravity_primary(id),
            _ => Err("共享工作区版仅支持打开默认窗口和查看对话列表。".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_index_is_read_only_and_flags_busy_threads() {
        let base = tempfile::tempdir().unwrap();
        let a = base.path();
        assert!(threads(a).unwrap().is_empty());
        let id = "test-id".to_owned();
        let db = a.join("conversation_summaries.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, project_id TEXT, parent_conversation_id TEXT, title TEXT, workspace_uris TEXT, last_modified_time TEXT, status TEXT, not_fully_idle INTEGER, step_count INTEGER, killed INTEGER)").unwrap();
        conn.execute("INSERT INTO conversation_summaries VALUES (?1,'p','','Test',?2,'2026-12-13','CASCADE_RUN_STATUS_IDLE',0,4,0)",[&id,r#"["file:///e%3A/Test%20Project"]"#]).unwrap();
        drop(conn);
        let before = fs::read(&db).unwrap();
        let result = threads(a).unwrap();
        assert_eq!(result[0]["folders"][0], r"e:\Test Project");
        assert_eq!(result[0]["idle"], true);
        assert_eq!(before, fs::read(&db).unwrap());
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode=WAL; UPDATE conversation_summaries SET not_fully_idle=1;",
        )
        .unwrap();
        assert_eq!(threads(a).unwrap()[0]["idle"], false);
    }
}
