const CONTINUE_PROMPT:&str="刚才任务因 Codex 账号额度耗尽而中断，CapySwitch 已切换账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const GOAL_CONTINUE_PROMPT:&str="刚才本任务的目标因 Codex 账号额度耗尽而中断，CapySwitch 已切换账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
const AUTH_REVOKED_CONTINUE_PROMPT:&str="刚才任务因原 Codex 账号登录失效而中断，CapySwitch 已自动切换到可用账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const AUTH_REVOKED_GOAL_CONTINUE_PROMPT:&str="刚才本任务的目标因原 Codex 账号登录失效而中断，CapySwitch 已自动切换到可用账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
use crate::{auth::*, data, engine::Core, login, services, Result};
use regex::Regex;
use serde_json::{json, Value as V};
use std::{
    collections::HashMap,
    path::Path,
    sync::{mpsc, LazyLock},
    time::{Duration, Instant},
};
pub const BUSY: &str = "其他任务仍在运行、排队或状态未确认，已暂缓切换。";
// Discovery and preflight deliberately have different selection rules.
// In particular, preflight must not resolve "most recent" a second time.
#[derive(Clone, Copy)]
pub enum Scan<'a> {
    Automatic,
    #[cfg(windows)]
    ClosedAt(i64),
    Manual,
    Verify(&'a V),
}
impl<'a> Scan<'a> {
    pub fn expected(self) -> Option<&'a V> {
        match self {
            Self::Verify(batch) => Some(batch),
            _ => None,
        }
    }
}

pub fn prompt(job: &V) -> String {
    if let Some(wake) = job["sleepUntil"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
    {
        return format!("CapySwitch 切换账号时中断了本对话的持续模式等待。原定唤醒时间为 {}。请先核对当前时间，若尚未到点，使用 clock.sleep 只等待剩余时间，到点后再继续原任务。若已到点，直接继续。遵守原有权限与审批要求，避免重复执行。", wake.to_rfc3339());
    }
    match (job["authRevoked"] == true, job["goal"].is_object()) {
        (true, true) => AUTH_REVOKED_GOAL_CONTINUE_PROMPT,
        (true, false) => AUTH_REVOKED_CONTINUE_PROMPT,
        (false, true) => GOAL_CONTINUE_PROMPT,
        (false, false) => CONTINUE_PROMPT,
    }
    .to_owned()
}
pub fn id(job: &V) -> String {
    job["failureKey"].as_str().map_or_else(
        || format!("{}:{}", text(&job["threadId"]), text(&job["turnId"])),
        String::from,
    )
}
pub fn from_turn(thread: &str, turn: &V, goal: &V, ended: bool, since: i64) -> Option<V> {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^You['’]ve hit your usage limit\. Upgrade to Pro \(https://chatgpt\.com/explore/pro\), visit https://chatgpt\.com/(?:codex/)?settings/usage to purchase more credits or try again at [^\r\n]{1,80}\.$").unwrap()
    });
    static EXPIRED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^Your access token could not be refreshed because your refresh token (?:was revoked|has expired|was already used)\.(?:\s+Please log out and sign in again\.)?$").unwrap()
    });
    if text(&turn["id"]).is_empty()
        || !matches!(
            text(&turn["status"]),
            "failed" | "interrupted" | "completed"
        )
    {
        return None;
    }
    let t = (turn["completedAt"].as_f64()? * 1000.) as i64;
    let error = &turn["error"];
    let code = text(
        error
            .get("codexErrorInfo")
            .unwrap_or(&error["codex_error_info"]),
    );
    let message = text(&error["message"]).trim();
    let msg = message
        .strip_prefix("Error running remote compact task: ")
        .unwrap_or(message);
    let revoked = matches!(code, "" | "unauthorized" | "other") && EXPIRED.is_match(msg);
    let limited = code == "usageLimitExceeded"
        || matches!(code, "" | "other")
            && (msg.eq_ignore_ascii_case(
                "Your workspace is out of credits. Add credits to continue.",
            ) || LIMIT.is_match(msg))
        || code == "other"
            && msg
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|s| s == "usage_limit_reached");
    let mut job = json!({"threadId":thread,"turnId":turn["id"],"phase":"waiting"});
    if (goal.is_null() || goal["status"] == "complete")
        && ended
        && turn["status"] == "completed"
        && t >= since
    {
        job["switchOnly"] = json!(true);
        job["completedAt"] = turn["completedAt"].clone();
        return Some(job);
    }
    if !goal.is_null() {
        if !matches!(text(&goal["status"]), "usageLimited" | "active")
            || goal["tokenBudget"]
                .as_i64()
                .is_some_and(|v| goal["tokensUsed"].as_i64().unwrap_or(v) >= v)
        {
            return None;
        }
        job["goal"] = goal.clone();
        job["failureKey"] = json!(format!(
            "{thread}:goal:{}:{}",
            text(&goal["goalId"]),
            text(&turn["id"])
        ));
        if goal["status"] == "usageLimited" {
            return (goal["updatedAt"].as_i64()? >= since).then_some(job);
        }
        if goal["createdAt"].as_i64()? > t.saturating_add(1000) {
            return None;
        }
    }
    if turn["status"] != "failed" || t < since || (!limited && !revoked) {
        return None;
    }
    if revoked {
        job["authRevoked"] = json!(true)
    }
    Some(job)
}
pub fn goals(home: &Path) -> Result<HashMap<String, V>> {
    if !std::fs::read_dir(home)?.flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with("goals_")
            && e.path().extension().is_some_and(|x| x == "sqlite")
    }) {
        return Ok(HashMap::new());
    }
    let db = data::readonly(&data::database(home, "goals")?)?;
    let mut stmt=db.prepare("SELECT thread_id, goal_id, objective, status, token_budget, tokens_used, time_used_seconds, created_at_ms, updated_at_ms FROM thread_goals")?;
    let mut rows = stmt.query([])?;
    let mut map = HashMap::new();
    while let Some(row) = rows.next()? {
        let thread: String = row.get(0)?;
        let status: String = row.get(3)?;
        let status = match status.as_str() {
            "usage_limited" => "usageLimited",
            "budget_limited" => "budgetLimited",
            "active" | "complete" | "blocked" | "paused" => &status,
            _ => return Err(BUSY.into()),
        };
        let goal = json!({"threadId":thread,"goalId":row.get::<_,String>(1)?,"objectiveHash":hash(&row.get::<_,String>(2)?),"status":status,"tokenBudget":row.get::<_,Option<i64>>(4)?,"tokensUsed":row.get::<_,i64>(5)?,"timeUsedSeconds":row.get::<_,i64>(6)?,"createdAt":row.get::<_,i64>(7)?,"updatedAt":row.get::<_,i64>(8)?});
        map.insert(thread, goal);
    }
    Ok(map)
}
fn matches(api: &V, g: &V, status: &str) -> bool {
    api["status"] == status
        && api["threadId"] == g["threadId"]
        && api["objective"].is_string()
        && hash(text(&api["objective"])) == g["objectiveHash"]
        && api["createdAt"] == g["createdAt"].as_i64().unwrap_or(-1000) / 1000
        && ["tokenBudget", "tokensUsed", "timeUsedSeconds"]
            .iter()
            .all(|k| api[*k] == g[*k])
}
impl Core {
    pub fn resume_goal(&mut self, expected: &V, account: &str) -> Result<()> {
        let id = text(&expected["threadId"]);
        let exe = login::executable()?;
        let mut child = services::Workers::default();
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut op =
            |op: &str, arg: V| child.call(op, &arg, &tx, &self.store.root, &self.store.home);
        op("rpcStart", json!([5, exe, self.store.home, false]))?;
        let mut send = |msg: V| -> Result<V> {
            op("rpcWrite", json!([5, format!("{msg}\n")]))?;
            if msg["id"].is_null() {
                return Ok(V::Null);
            }
            while let Ok(crate::engine::Event::Deliver(event)) =
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if let Ok(res) = serde_json::from_str::<V>(text(&event["data"])) {
                    if res["id"] == msg["id"] && res["error"].is_null() {
                        return Ok(res["result"].clone());
                    }
                }
            }
            Err("无法确认 Codex 目标状态。".into())
        };
        send(
            json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codexauth_goal_recovery","version":"1"},"capabilities":{"experimentalApi":true}}}),
        )?;
        send(json!({"method":"initialized"}))?;
        let before = send(json!({"id":2,"method":"thread/goal/get","params":{"threadId":id}}))?;
        if !matches(&before["goal"], expected, "usageLimited")
            || goals(&self.store.home)?.get(id) != Some(expected)
        {
            return Err("目标已改变。".into());
        }
        self.assert_active(account)?;
        let after = send(
            json!({"id":3,"method":"thread/goal/set","params":{"threadId":id,"status":"active"}}),
        )?;
        if !matches(&after["goal"], expected, "active") {
            return Err("未能确认原目标已恢复。".into());
        }
        Ok(())
    }
}
