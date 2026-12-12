// macOS local desktop history. Every idle check uses one read-only SQLite snapshot.
use crate::{
    auth::*,
    data,
    engine::Core,
    jobs::{self, BUSY},
    login, services, Result,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;
fn open(home: &Path) -> Result<Connection> {
    let db = data::readonly(&data::database(home, "state")?)?;
    for (alias, name) in [("history", "thread_history"), ("queue", "queue")] {
        let mut u = tauri::Url::from_file_path(data::database(home, name)?).map_err(|_| BUSY)?;
        u.set_query(Some("mode=ro"));
        db.execute(&format!("ATTACH DATABASE ? AS {alias}"), [u.as_str()])?;
    }
    db.execute_batch("BEGIN")?;
    Ok(db)
}
fn physical<'a>(id: &str, path: &'a str) -> Option<&'a str> {
    let name = Path::new(path)
        .file_name()?
        .to_str()?
        .strip_suffix(".jsonl")?;
    let suffix = name.strip_prefix("rollout-")?.get(20..)?;
    let other = suffix.strip_prefix(id)?.strip_prefix('_')?;
    (other != id && other.len() == 36 && Uuid::parse_str(other).is_ok()).then_some(other)
}
fn tail(path: &str, start: u64, end: u64, max: u64) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() || end <= start {
        return Err(BUSY.into());
    }
    let len = (end - start).min(max);
    file.seek(SeekFrom::Start(end - len))?;
    let mut data = vec![0; len as usize];
    file.read_exact(&mut data)?;
    if data.last() != Some(&b'\n') {
        return Err(BUSY.into());
    }
    Ok(data)
}
fn at_limit(path: &str, turn: &V) -> Result<bool> {
    let data = tail(
        path,
        turn["start"].as_u64().ok_or(BUSY)?,
        turn["end"].as_u64().ok_or(BUSY)?,
        262144,
    )?;
    let mut lines = data.split(|b| *b == b'\n').rev().filter(|l| !l.is_empty());
    let last: V = serde_json::from_slice(lines.next().ok_or(BUSY)?)?;
    if last["type"] != "event_msg"
        || last["payload"]["type"] != "task_complete"
        || last["payload"]["turn_id"] != turn["id"]
    {
        return Ok(false);
    }
    for line in lines {
        let item: V = serde_json::from_slice(line)?;
        if item["type"] != "event_msg" {
            continue;
        }
        let p = &item["payload"];
        match text(&p["type"]) {
            "task_started" | "task_complete" | "turn_aborted" => break,
            "token_count" if p["rate_limits"]["limit_id"] == "codex" => {
                return Ok(["primary", "secondary"]
                    .iter()
                    .any(|k| p["rate_limits"][*k]["used_percent"].as_f64() == Some(100.)))
            }
            _ => {}
        }
    }
    Ok(false)
}
fn turn(db: &Connection, id: &str) -> Result<Option<V>> {
    Ok(db.query_row("SELECT turn_id,status,completed_at,error_json,rollout_byte_offset,rollout_end_byte_offset FROM history.thread_turns WHERE thread_id=? ORDER BY rollout_ordinal DESC LIMIT 1",[id],|row|{
    let error=row.get::<_,Option<String>>(3)?.and_then(|s|serde_json::from_str::<V>(&s).ok());
    Ok(json!({"id":row.get::<_,String>(0)?,"status":row.get::<_,String>(1)?,"completedAt":row.get::<_,Option<f64>>(2)?,"error":error,"start":row.get::<_,Option<i64>>(4)?,"end":row.get::<_,Option<i64>>(5)?}))
 }).optional()?)
}
fn caught_up(
    db: &Connection,
    id: &str,
    path: &str,
    physical: Option<&str>,
    turn: &V,
) -> Result<()> {
    let offset=db.query_row("SELECT next_rollout_byte_offset FROM history.thread_history_projection_state WHERE thread_id=?",[physical.unwrap_or(id)],|r|r.get::<_,u64>(0))?;
    let stat = match fs::metadata(path) {
        Ok(stat) => stat,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && physical.is_none() => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if stat.len() != offset {
        return Err(BUSY.into());
    }
    if physical.is_none() {
        return Ok(());
    }
    for line in tail(path, 0, offset, 65536)?
        .split(|b| *b == b'\n')
        .rev()
        .filter(|l| !l.is_empty())
    {
        let item: V = serde_json::from_slice(line)?;
        let p = &item["payload"];
        if item["type"] != "event_msg" {
            return Err(BUSY.into());
        }
        if p["type"] == "thread_settings_applied" {
            continue;
        }
        let after = fs::metadata(path)?;
        if p["turn_id"] == turn["id"]
            && (p["type"] == "turn_aborted" && turn["status"] == "interrupted"
                || p["type"] == "task_complete"
                    && matches!(text(&turn["status"]), "failed" | "completed"))
            && stat.ino() == after.ino()
            && stat.len() == after.len()
            && stat.modified()? == after.modified()?
        {
            return Ok(());
        }
        break;
    }
    Err(BUSY.into())
}
fn bundle() -> Result<PathBuf> {
    let exe = login::executable()?;
    exe.ancestors()
        .find(|p| {
            p.extension().is_some_and(|s| s == "app")
                && p.file_name()
                    .is_some_and(|s| s == "Codex.app" || s == "ChatGPT.app")
        })
        .map(Path::to_owned)
        .ok_or_else(|| BUSY.into())
}
impl Core {
    pub fn desktop_quota(&mut self, _workspace: &str) -> Result<V> {
        Err("请使用在线额度查询。".into())
    }
    pub fn scan_jobs(&self, cutoff: i64, strict: bool) -> Result<Vec<V>> {
        let home = &self.store.home;
        let db = open(home)?;
        if db.query_row("SELECT EXISTS(SELECT 1 FROM queue.queued_items) OR EXISTS(SELECT 1 FROM history.thread_turns WHERE status='inProgress')",[],|r|r.get::<_,bool>(0))?{return Err(BUSY.into())}
        let goals = jobs::goals(home)?;
        let mut stmt=db.prepare("SELECT id,updated_at,history_mode,source,originator,rollout_path FROM threads WHERE archived=0 ORDER BY updated_at DESC")?;
        let mut rows = stmt.query([])?;
        let mut found = vec![];
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let path: String = row.get(5)?;
            let pair = physical(&id, &path);
            let current = match pair.map(|p| turn(&db, p)).transpose()?.flatten() {
                Some(t) => t,
                None => turn(&db, &id)?.ok_or(BUSY)?,
            };
            if row.get::<_, String>(2)? != "paginated"
                || !matches!(
                    text(&current["status"]),
                    "completed" | "failed" | "interrupted"
                )
            {
                return Err(BUSY.into());
            }
            if strict {
                caught_up(&db, &id, &path, pair, &current)?
            }
            let goal = goals.get(&id).unwrap_or(&V::Null);
            if row.get::<_, String>(3)? != "vscode"
                || row.get::<_, String>(4)? != "Codex Desktop"
                || Uuid::parse_str(&id).is_err()
                || row
                    .get::<_, i64>(1)?
                    .saturating_mul(1000)
                    .max(goal["updatedAt"].as_i64().unwrap_or(0))
                    < cutoff
            {
                continue;
            }
            let ended =
                current["status"] == "completed" && at_limit(&path, &current).unwrap_or(false);
            if let Some(job) = jobs::from_turn(&id, &current, goal, ended, cutoff) {
                found.push(job)
            }
        }
        Ok(found)
    }
    pub fn read_turn(&self, id: &str) -> Result<V> {
        let db = open(&self.store.home)?;
        let path:String=db.query_row("SELECT rollout_path FROM threads WHERE id=? AND archived=0 AND source='vscode' AND originator='Codex Desktop' AND history_mode='paginated'",[id],|r|r.get(0))?;
        if let Some(t) = physical(id, &path)
            .map(|v| turn(&db, v))
            .transpose()?
            .flatten()
        {
            return Ok(t);
        }
        turn(&db, id)?.ok_or_else(|| BUSY.into())
    }
    pub fn automatic_stop(&mut self, source: &str) -> Result<()> {
        let exe = login::executable()?;
        let app = bundle()?;
        let help = services::run("run", &json!([exe, ["queue", "--help"], 5000]))?;
        if !text(&help).contains("--thread") || !text(&help).contains("--message") {
            return Err("当前 Codex 缺少队列接口。".into());
        }
        let output = services::run(
            "run",
            &json!(["/bin/ps", ["-xo", "pid=,ppid=,comm="], 5000]),
        )?;
        let mut table = HashMap::new();
        let mut apps = vec![];
        for line in text(&output).lines() {
            let mut parts = line.split_whitespace();
            let mut number = || parts.next().and_then(|s| s.parse::<u32>().ok()).ok_or(BUSY);
            let pid = number()?;
            let parent = number()?;
            let path = parts.collect::<Vec<_>>().join(" ");
            if path.ends_with("/Codex") || path.ends_with("/ChatGPT") {
                apps.push(pid)
            }
            table.insert(pid, (parent, path));
        }
        let [pid] = apps[..] else {
            return Err(BUSY.into());
        };
        if Path::new(&table[&pid].1)
            != app
                .join("Contents/MacOS")
                .join(app.file_stem().ok_or(BUSY)?)
        {
            return Err(BUSY.into());
        }
        for (id, (_, path)) in &table {
            if !path.ends_with("/codex") {
                continue;
            }
            let mut parent = *id;
            let mut seen = HashSet::new();
            while parent != pid {
                if !seen.insert(parent) {
                    return Err(BUSY.into());
                }
                parent = table.get(&parent).ok_or(BUSY)?.0
            }
        }
        self.validate_batch(&self.recovery.journal["pending"]["jobs"], true)?;
        self.assert_active(source)?;
        self.worker("terminateDesktop", json!([pid, "SIGTERM"]))?;
        self.client = Some(app.to_string_lossy().to_string());
        self.wait_exit()
    }
    pub fn navigate(&self, id: &str, wake: bool) -> Result<()> {
        Uuid::parse_str(id).map_err(|_| BUSY)?;
        let url = if wake {
            format!("codex://threads/wake/{id}")
        } else {
            format!("codex://threads/{id}?hostId=local")
        };
        services::run(
            "run",
            &json!(["/usr/bin/open", ["-a", bundle()?, "-u", url], 8000]),
        )?;
        Ok(())
    }
    pub fn send_job(&self, job: &V, account: &str) -> Result<()> {
        let id = text(&job["threadId"]);
        Uuid::parse_str(id).map_err(|_| BUSY)?;
        let turn = self.read_turn(id)?;
        if turn["id"] != job["turnId"]
            || !matches!(
                text(&turn["status"]),
                "completed" | "failed" | "interrupted"
            )
        {
            return Err(BUSY.into());
        }
        let db = open(&self.store.home)?;
        if db.query_row("SELECT EXISTS(SELECT 1 FROM queue.queued_items)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err(BUSY.into());
        }
        self.assert_active(account)?;
        services::run(
            "run",
            &json!([
                login::executable()?,
                ["queue", "--thread", id, "--message", jobs::prompt(job)],
                15000
            ]),
        )?;
        self.assert_active(account)?;
        self.navigate(id, true)
    }
    pub fn confirmed(&self, job: &V, turn: &V) -> Result<bool> {
        let db = open(&self.store.home)?;
        let id = text(&job["threadId"]);
        let path: String =
            db.query_row("SELECT rollout_path FROM threads WHERE id=?", [id], |r| {
                r.get(0)
            })?;
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM history.thread_turns v JOIN history.thread_items i ON i.thread_id=v.thread_id AND i.turn_id=v.turn_id AND i.item_id=v.first_user_item_id WHERE v.thread_id IN (?,?) AND v.turn_id=? AND i.item_type='userMessage' AND json_extract(i.item_json,'$.content[0].text')=?)",[id,physical(id,&path).unwrap_or(id),text(&turn["id"]),jobs::prompt(job)],|r|r.get(0))?)
    }
}
