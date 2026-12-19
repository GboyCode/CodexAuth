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
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    sync::mpsc,
    time::Duration,
};
const PREFIX: &str = r"\\.\pipe\";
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
        found.ok_or_else(|| BUSY.into())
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
    fn read(&self, id: &str, anchor: &str, status_only: bool) -> Result<V> {
        let mut args = json!({"threadId":id,"hostId":"local","turnLimit":1,"includeOutputs":false,"maxOutputCharsPerItem":0});
        if status_only {
            args["cursor"]=json!(json!({"requestedThreadId":id,"rolloutOrdinal":1,"includeAnchor":false,"scope":{"kind":"turns"}}).to_string())
        }
        let result = match self.call("read_thread", args, anchor, None) {
            Err(e) if status_only && e.code == "CURSOR" => return self.read(id, anchor, false),
            r => r?,
        };
        let t = &result["thread"];
        if t["id"] != id
            || t["kind"] != "codex"
            || t["hostId"] != "local"
            || !matches!(
                text(&t["status"]["type"]),
                "idle" | "notLoaded" | "systemError"
            )
            || !result["turns"].is_array()
            || matches!(
                text(&result["turns"][0]["status"]),
                "inProgress" | "running"
            )
        {
            return Err(BUSY.into());
        }
        Ok(result["turns"][0].clone())
    }
}
fn metadata(core: &Core) -> Result<(String, BTreeMap<String, i64>)> {
    let db = data::readonly(&data::database(&core.store.home, "state")?)?;
    let mut stmt =
        db.prepare("SELECT id,updated_at FROM threads WHERE archived=0 ORDER BY updated_at DESC")?;
    let mut rows = stmt.query([])?;
    let mut map = BTreeMap::new();
    let mut anchor = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        anchor.get_or_insert(id.clone());
        map.insert(id, row.get::<_, i64>(1)?.saturating_mul(1000));
    }
    Ok((anchor.ok_or(BUSY)?, map))
}
impl Core {
    pub fn desktop_quota(&mut self, workspace: &str) -> Result<V> {
        let v =
            Bridge::connect(self)?.call("get_usage_limits", json!({}), &metadata(self)?.0, None)?;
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
    pub fn scan_jobs(&self, cutoff: i64, strict: bool) -> Result<Vec<V>> {
        let (anchor, mut map) = metadata(self)?;
        let bridge = Bridge::connect(self)?;
        let list = bridge.call("list_threads", json!({"limit":50}), &anchor, None)?;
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
        {
            if t["kind"] != "codex" || t["hostId"] != "local" {
                continue;
            }
            if matches!(
                t["status"]["type"].as_str().unwrap_or(text(&t["status"])),
                "active" | "running" | "inProgress"
            ) {
                return Err(BUSY.into());
            }
            map.entry(t["id"].as_str().ok_or(BUSY)?.into())
                .or_insert(ms());
        }
        let goals = jobs::goals(&self.store.home)?;
        let mut found = vec![];
        for (id, t) in map {
            let goal = goals.get(&id).unwrap_or(&V::Null);
            if t.max(goal["updatedAt"].as_i64().unwrap_or(0)) < cutoff {
                if strict {
                    bridge.read(&id, &anchor, true)?;
                }
                continue;
            }
            let turn = bridge.read(&id, &anchor, false)?;
            if let Some(j) = jobs::from_turn(&id, &turn, goal, false, cutoff) {
                found.push(j)
            }
        }
        Ok(found)
    }
    pub fn read_turn(&self, id: &str) -> Result<V> {
        Bridge::connect(self)?.read(id, id, false)
    }
    pub fn automatic_stop(&mut self, source: &str) -> Result<()> {
        self.validate_batch(&self.recovery.journal["pending"]["jobs"], true)?;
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
        let bridge = Bridge::connect(self)?;
        if bridge.read(id, id, false)?["id"] != job["turnId"] {
            return Err(BUSY.into());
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
        Ok(turn["id"].is_string() && turn["id"] != job["turnId"])
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct SimulatedDesktop {
    pub turn: std::cell::RefCell<V>,
    pub confirmations: std::cell::Cell<bool>,
    pub running: std::cell::Cell<bool>,
    pub sent: std::cell::RefCell<Vec<V>>,
}

#[cfg(test)]
impl SimulatedDesktop {
    fn call(&self, tool: &str, args: V) -> Result<V> {
        assert!(self.running.get());
        Ok(match tool {
            "list_threads" => json!({"threads":[]}),
            "read_thread" => {
                json!({"thread":{"id":args["threadId"],"hostId":"local","kind":"codex","status":{"type":"idle"}},"turns":[*self.turn.borrow()]})
            }
            "send_message_to_thread" => {
                self.sent.borrow_mut().push(args);
                V::Null
            }
            "navigate_to_codex_page" => V::Null,
            _ => panic!("Unexpected tool {tool}"),
        })
    }
}
