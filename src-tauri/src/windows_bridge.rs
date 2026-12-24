// Each request owns a bounded one-shot pipe. No write operation is retried.
use crate::{
    auth::*,
    data,
    engine::{Core, Event},
    jobs::{self, BUSY},
    quota,
    services::Workers,
    Result,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value as V};
use std::{collections::HashSet, fs, sync::mpsc, time::Duration};
mod interruptions;
const PREFIX: &str = r"\\.\pipe\";
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Status,
    Turn,
    Receipt,
}

struct Bridge<'a> {
    core: &'a Core,
    path: String,
}
fn valid(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .and_then(|s| {
            s.strip_prefix("codex-app-tools-")
                .or_else(|| s.strip_prefix("codex-browser-use-"))
        })
        .is_some_and(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok())
}
impl<'a> Bridge<'a> {
    fn connect(core: &'a Core) -> Result<Self> {
        #[cfg(test)]
        if core.recovery.desktop.is_some() {
            return Ok(Self {
                core,
                path: String::new(),
            });
        }
        let mut paths = HashSet::new();
        if let Ok(p) = std::env::var("CODEX_APP_TOOLS_PIPE_PATH") {
            paths.insert(p);
        }
        if let Ok(entries) = fs::read_dir(PREFIX) {
            for e in entries.flatten() {
                paths.insert(format!("{PREFIX}{}", e.file_name().to_string_lossy()));
            }
        }
        let mut found = None;
        for path in paths.into_iter().filter(|p| valid(p)) {
            let bridge = Self { core, path };
            let Ok(v) = bridge.request("tools/list", json!({"threadStartKind":"all"}), None) else {
                continue;
            };
            let Some(tools) = v["tools"].as_array() else {
                continue;
            };
            if [
                "read_thread",
                "list_threads",
                "send_message_to_thread",
                "get_usage_limits",
                "navigate_to_codex_page",
            ]
            .iter()
            .all(|name| {
                tools
                    .iter()
                    .any(|t| t["namespace"] == "codex_app" && t["name"] == *name)
            }) {
                if found.is_some() {
                    return Err(BUSY.into());
                }
                found = Some(bridge)
            }
        }
        found.ok_or_else(|| crate::Fail::new("RECOVERY_WAIT", "正在等待 Codex 桌面端就绪。"))
    }
    fn request(&self, method: &str, params: V, account: Option<&str>) -> Result<V> {
        let bytes =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","method":method,"params":params,"id":1}))?;
        let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
        frame.extend(bytes);
        let mut child = Workers::default();
        let (tx, rx) = mpsc::channel();
        let mut run = |op: &str, arg: V| {
            child.call(op, &arg, &tx, &self.core.store.root, &self.core.store.home)
        };
        let receive = |kind: &str| -> Result<V> {
            match rx.recv_timeout(Duration::from_secs(if method == "tools/list" {
                4
            } else {
                16
            })) {
                Ok(Event::Deliver(e)) if e["event"] == kind => Ok(e["data"].clone()),
                _ => Err(BUSY.into()),
            }
        };
        run("pipeStart", json!([3, self.path]))?;
        receive("connect")?;
        if let Some(id) = account {
            self.core.assert_active(id)?
        }
        run("pipeWrite", json!([3, B64.encode(frame)]))?;
        let data = B64.decode(text(&receive("data")?)).map_err(|_| BUSY)?;
        let message: V = serde_json::from_slice(data.get(4..).ok_or(BUSY)?)?;
        if message["jsonrpc"] != "2.0" || message["id"] != 1 || !message["error"].is_null() {
            return Err(BUSY.into());
        }
        Ok(message["result"].clone())
    }
    fn call(&self, tool: &str, args: V, id: &str, account: Option<&str>) -> Result<V> {
        #[cfg(test)]
        if let Some(desktop) = &self.core.recovery.desktop {
            if let Some(id) = account {
                self.core.assert_active(id)?;
            }
            return desktop.call(tool, args);
        }
        let v=self.request("tools/call",json!({"namespace":"codex_app","tool":tool,"arguments":args,"threadId":id,"callerSource":"codex","callId":format!("codexauth-{}",uuid()),"turnId":"codexauth-auto-recovery"}),account)?;
        let items = v["contentItems"].as_array().ok_or(BUSY)?;
        if v["success"] != true {
            if items.iter().any(|i| {
                ["invalid cursor", "unknown cursor for thread"]
                    .iter()
                    .any(|prefix| text(&i["text"]).to_lowercase().starts_with(prefix))
            }) {
                return Err(crate::Fail::new("CURSOR", BUSY));
            }
            return Err(BUSY.into());
        }
        items
            .iter()
            .filter(|i| i["type"] == "inputText")
            .find_map(|i| serde_json::from_str(text(&i["text"])).ok())
            .ok_or_else(|| BUSY.into())
    }
    fn read(&self, id: &str, anchor: &str, mode: ReadMode) -> Result<V> {
        let args = json!({"threadId":id,"hostId":"local","turnLimit":1,"includeTurns":mode!=ReadMode::Status,
            "itemLimit":if mode==ReadMode::Receipt {100} else {1},
            "includeOutputs":false,"maxOutputCharsPerItem":0});
        let result = self.call("read_thread", args, anchor, None)?;
        let t = &result["thread"];
        let turn = &result["turns"][0];
        let in_progress = mode == ReadMode::Receipt
            && t["status"]["type"] == "active"
            && turn["status"] == "inProgress";
        if t["id"] != id || !local(t) || (!idle(t) && !in_progress) {
            return Err(BUSY.into());
        }
        if mode == ReadMode::Status {
            return Ok(V::Null);
        }
        if !turn["id"].is_string()
            || !in_progress
                && !matches!(
                    text(&turn["status"]),
                    "failed" | "interrupted" | "completed"
                )
        {
            return Err(BUSY.into());
        }
        Ok(turn.clone())
    }
}

fn local(t: &V) -> bool {
    t["kind"] == "codex" && t["hostId"] == "local"
}

fn idle(t: &V) -> bool {
    matches!(
        t["status"]["type"].as_str().unwrap_or(text(&t["status"])),
        "idle" | "notLoaded" | "systemError"
    )
}

// The database supplies a routing anchor, never the choice of task. The
// desktop's Recent list is ordered independently of SQLite and thread IDs.
fn metadata(core: &Core, strict: bool) -> Result<(String, HashSet<String>)> {
    let db = data::readonly(&data::database(&core.store.home, "state")?)?;
    let mut stmt =
        db.prepare("SELECT id FROM threads WHERE archived=0 ORDER BY updated_at DESC LIMIT ?1")?;
    let mut rows = stmt.query([if strict { -1 } else { 1 }])?;
    let mut ids = HashSet::new();
    let mut anchor = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        anchor.get_or_insert(id.clone());
        ids.insert(id);
    }
    Ok((anchor.ok_or(BUSY)?, ids))
}

fn check_list(list: &V, unseen: &mut HashSet<String>) -> Result<()> {
    if !list["threads"].is_array()
        || ["unavailableHosts", "unavailableSources"]
            .iter()
            .any(|k| !list[*k].is_null() && !list[*k].as_array().is_some_and(Vec::is_empty))
    {
        return Err(BUSY.into());
    }
    for t in ["threads", "pinnedThreads"]
        .iter()
        .flat_map(|k| list[*k].as_array().into_iter().flatten())
        .filter(|t| local(t))
    {
        if !idle(t) {
            return Err(BUSY.into());
        }
        unseen.remove(t["id"].as_str().ok_or(BUSY)?);
    }
    Ok(())
}

fn first_recent(list: &V) -> Option<&str> {
    let pinned = list["pinnedThreads"].as_array();
    list["threads"]
        .as_array()?
        .iter()
        .find(|t| local(t) && !pinned.is_some_and(|a| a.iter().any(|p| p["id"] == t["id"])))?["id"]
        .as_str()
        .filter(|id| !id.is_empty())
}

impl Core {
    pub fn desktop_quota(&mut self, workspace: &str) -> Result<V> {
        let v = Bridge::connect(self)?.call(
            "get_usage_limits",
            json!({}),
            &metadata(self, false)?.0,
            None,
        )?;
        if v["accountId"] != workspace {
            return Err(BUSY.into());
        }
        let mut q = quota::usage(&v, workspace, ms())?;
        q["source"] = json!("local-desktop");
        if let Some(allowed) = v["ordinaryUsageAllowed"].as_bool() {
            q["allowed"] = json!(allowed)
        }
        Ok(q)
    }
    pub fn scan_jobs(&self, cutoff: i64, scan: jobs::Scan<'_>) -> Result<Vec<V>> {
        let expected = scan.expected();
        let strict = expected.is_some();
        let (anchor, mut unseen) = metadata(self, strict)?;
        let bridge = Bridge::connect(self)?;
        let list = bridge.call("list_threads", json!({"limit":50}), &anchor, None)?;
        if let jobs::Scan::Automatic | jobs::Scan::ClosedAt(_) = scan {
            let until = match scan {
                jobs::Scan::ClosedAt(t) => t,
                _ => i64::MAX,
            };
            return interruptions::discover(&bridge, &list, &anchor, cutoff, until);
        }
        check_list(&list, &mut unseen)?;
        let pending = &self.recovery.journal["pending"];
        let already_switched = pending["stage"] == "switched"
            || pending["attempted"]
                .as_array()
                .is_some_and(|ids| ids.len() > 1);
        let id = if let Some(batch) = expected {
            let id = batch[0]["threadId"].as_str().ok_or(BUSY)?;
            // The manual dialog promises the first recent task. Automatic
            // discovery pins the actual failure, even if it ran in background.
            if self.recovery.manual() && !already_switched && first_recent(&list) != Some(id) {
                return Err(BUSY.into());
            }
            if !already_switched
                && !interruptions::listed(&list, id)
                && !interruptions::desktop_thread(&self.store.home, id, cutoff)?
            {
                return Err(BUSY.into());
            }
            id
        } else if let Some(id) = first_recent(&list) {
            id
        } else {
            return Ok(vec![]);
        };
        if strict {
            // Check other local work before closing the desktop. History
            // pages provide statuses in batches without reading chat text.
            unseen.remove(id);
            let mut args = json!({"mode":"history","hostId":"local","source":"codex","limit":50});
            let mut cursors = HashSet::new();
            while !unseen.is_empty() {
                let page = bridge.call("list_threads", args.clone(), &anchor, None)?;
                check_list(&page, &mut unseen)?;
                let Some(next) = page["nextCursor"].as_str().filter(|v| !v.is_empty()) else {
                    break;
                };
                if !cursors.insert(next.to_owned()) || cursors.len() > 200 {
                    return Err(BUSY.into());
                }
                args["cursor"] = json!(next);
            }
            for other in unseen {
                bridge.read(&other, &anchor, ReadMode::Status)?;
            }
            interruptions::check_queue(&self.store.home)?;
        }
        let goals = jobs::goals(&self.store.home)?;
        let goal = goals.get(id).unwrap_or(&V::Null);
        let turn = bridge.read(id, &anchor, ReadMode::Turn)?;
        Ok(jobs::from_turn(id, &turn, goal, false, cutoff)
            .into_iter()
            .collect())
    }
    pub fn read_turn(&self, id: &str) -> Result<V> {
        Bridge::connect(self)?.read(id, id, ReadMode::Turn)
    }
    pub fn read_receipt(&self, job: &V) -> Result<V> {
        let id = text(&job["threadId"]);
        let turn = Bridge::connect(self)?.read(id, id, ReadMode::Receipt)?;
        if turn["status"] == "inProgress" && !self.confirmed(job, &turn)? {
            return Err(BUSY.into());
        }
        Ok(turn)
    }
    pub fn automatic_stop(&mut self, source: &str) -> Result<()> {
        let pending = &self.recovery.journal["pending"];
        if pending["quotaFirst"] == true {
            if !self.quota_first_enabled()
                || pending["manual"] == true
                || pending["stage"] != "switching"
            {
                return Err(BUSY.into());
            }
        } else {
            self.validate_batch(&pending["jobs"])?;
        }
        self.assert_active(source)?;
        self.check_recovery_restart()?;
        self.assert_active(source)?;
        if !self.stop_client(false)? {
            return Err(BUSY.into());
        }
        Ok(())
    }
    pub fn navigate(&self, id: &str, _wake: bool) -> Result<()> {
        Bridge::connect(self)?.call("navigate_to_codex_page", json!({"threadId":id}), id, None)?;
        Ok(())
    }
    pub fn send_job(&self, job: &V, account: &str) -> Result<()> {
        let id = text(&job["threadId"]);
        // Only failures before the write can safely return to the waiting phase.
        let not_sent = |_| crate::Fail::new("NOT_SENT", BUSY);
        let bridge = Bridge::connect(self).map_err(not_sent)?;
        if bridge.read(id, id, ReadMode::Turn).map_err(not_sent)?["id"] != job["turnId"] {
            return Err(crate::Fail::new("NOT_SENT", BUSY));
        }
        bridge.call(
            "send_message_to_thread",
            json!({"threadId":id,"hostId":"local","prompt":jobs::prompt(job)}),
            id,
            Some(account),
        )?;
        Ok(())
    }
    pub fn confirmed(&self, job: &V, turn: &V) -> Result<bool> {
        if !turn["id"].is_string() || turn["id"] == job["turnId"] {
            return Ok(false);
        }
        // A running task must be attributable to this exact continuation.
        // Some older clients omit items on completed turns.
        if turn["status"] == "completed" && turn.get("items").is_none() {
            return Ok(true);
        }
        let sent = job["sentAt"].as_i64().unwrap_or_default();
        let started = turn["startedAt"]
            .as_f64()
            .or_else(|| turn["completedAt"].as_f64());
        if sent <= 0 || !started.is_some_and(|t| t >= (sent / 1000) as f64) {
            return Ok(false);
        }
        Ok(turn["items"].as_array().is_some_and(|items| {
            let mut messages = items.iter().filter(|item| item["type"] == "userMessage");
            messages.next().is_some_and(|message| {
                message["content"].as_array().is_some_and(|content| {
                    content.len() == 1 && content[0]["text"] == jobs::prompt(job)
                })
            }) && messages.next().is_none()
        }))
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct SimulatedDesktop {
    pub turn: std::cell::RefCell<V>,
    pub recent: std::cell::RefCell<V>,
    pub history: std::cell::RefCell<V>,
    pub turns: std::cell::RefCell<V>,
    pub events: std::cell::RefCell<Vec<String>>,
    pub unavailable: std::cell::Cell<bool>,
    pub conflict: std::cell::Cell<bool>,
    pub blocked_stop: std::cell::Cell<bool>,
    pub failed_start: std::cell::Cell<bool>,
    pub missing_after_open: std::cell::Cell<bool>,
    pub lost_ack: std::cell::Cell<bool>,
    pub confirmations: std::cell::Cell<bool>,
    pub running: std::cell::Cell<bool>,
    pub sent: std::cell::RefCell<Vec<V>>,
}

#[cfg(test)]
impl SimulatedDesktop {
    fn call(&self, tool: &str, args: V) -> Result<V> {
        if !self.running.get() || self.unavailable.get() {
            return Err(BUSY.into());
        }
        let id = text(&args["threadId"]);
        Ok(match tool {
            "list_threads" if args["mode"] == "history" => self.history.borrow().clone(),
            "list_threads" => self.recent.borrow().clone(),
            "read_thread" => {
                let turn = self
                    .turns
                    .borrow()
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| self.turn.borrow().clone());
                let state = if turn["status"] == "inProgress" {
                    "active"
                } else {
                    "idle"
                };
                json!({"thread":{"id":id,"hostId":"local","kind":"codex","status":{"type":state}},"turns":[turn]})
            }
            "send_message_to_thread" => {
                self.events.borrow_mut().push(format!("send:{id}"));
                self.sent.borrow_mut().push(args);
                if self.lost_ack.get() {
                    return Err(BUSY.into());
                }
                V::Null
            }
            "navigate_to_codex_page" => {
                self.events.borrow_mut().push(format!("open:{id}"));
                if self.missing_after_open.get() {
                    self.unavailable.set(true);
                }
                V::Null
            }
            _ => panic!("Unexpected tool {tool}"),
        })
    }
}
