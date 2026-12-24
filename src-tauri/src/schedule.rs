use crate::{auth::*, data, engine::Core, online::Query, Result};
use serde_json::{json, Value as V};
use std::collections::{HashMap, VecDeque};
pub struct Schedule {
    pub tray_expiry: std::cell::Cell<i64>,
    pub sync: i64,
    pub logs: i64,
    pub backoff: i64,
    pub attempt: V,
    pub keep_at: V,
    pub sync_at: V,
    update: i64,
    keep: i64,
    subscription: i64,
    revocation: i64,
    automatic: i64,
    desktop: i64,
    recovery: i64,
    space: i64,
    queue: VecDeque<(String, Job)>,
    due: HashMap<String, i64>,
}
#[derive(Clone, Copy, PartialEq)]
enum Job {
    Check,
    Desktop,
    Keep,
    Subscription,
}
fn permanent_login_failure(target: &str, msg: &str) -> bool {
    let reasons = [
        "token_revoked",
        "refresh_token_invalidated",
        "refresh_token_expired",
        "refresh_token_reused",
        "invalid_grant",
    ];
    if target == "feedback_tags" {
        return msg.contains("auth_recovery_outcome=\"recovery_failed_permanent\"")
            || msg.contains("auth_recovery_followup_success=\"false\"")
                && reasons
                    .iter()
                    .any(|k| msg.contains(&format!("auth_error_code=\"{k}\"")));
    }
    if target.starts_with("codex_login")
        && msg.contains("Failed to refresh token")
        && reasons.iter().any(|k| msg.contains(k))
    {
        return true;
    }
    (target.starts_with("codex_login") || target.starts_with("codex_core"))
        && ["was revoked", "was already used", "has expired"]
            .iter()
            .any(|reason| {
                msg.contains(&format!(
                    "Your access token could not be refreshed because your refresh token {reason}"
                ))
            })
}

fn jitter(range: i64) -> i64 {
    (uuid::Uuid::new_v4().as_u128() % range as u128) as i64
}
impl Schedule {
    pub fn new() -> Self {
        let t = ms();
        Self {
            tray_expiry: std::cell::Cell::new(i64::MAX),
            sync: t + 1500,
            logs: t + 3000,
            backoff: 0,
            attempt: V::Null,
            keep_at: V::Null,
            sync_at: V::Null,
            update: t + 3000,
            keep: t + 90000,
            subscription: t + 10000,
            revocation: t + 5000,
            automatic: t + 120000,
            desktop: t + 5000,
            recovery: t + 3000,
            space: t,
            queue: VecDeque::new(),
            due: HashMap::new(),
        }
    }
    pub fn retry(&self) -> V {
        if self.backoff > ms() {
            json!(self.backoff)
        } else {
            V::Null
        }
    }
    pub fn next(&self, r: &V, enabled: bool) -> V {
        if enabled && r["needsReauth"] != true {
            json!(self.due.get(text(&r["id"])).map(|d| (*d).max(self.backoff)))
        } else {
            V::Null
        }
    }
    fn push(&mut self, id: &str, job: Job) {
        // A scheduled check already tries the desktop first.
        if job == Job::Desktop && self.queue.iter().any(|(k, j)| k == id && *j == Job::Check) {
            return;
        }
        if job == Job::Check {
            self.queue.retain(|(k, j)| k != id || *j != Job::Desktop);
        }
        let item = (id.to_owned(), job);
        if !self.queue.contains(&item) {
            self.queue.push_back(item)
        }
    }
    fn schedule(&mut self, r: &V, initial: bool) {
        let t = ms();
        let mut next = t + 3600000 + jitter(3600000);
        let q = &r["quotaSnapshot"];
        if initial && t - time(&q["checkedAt"]) >= 3600000 {
            next = t + 120000 + jitter(5000)
        }
        for k in ["session", "weekly"] {
            let w = &q[k];
            let at = (w["resetsAt"].as_f64().unwrap_or(0.) * 1000.) as i64;
            if at > t && w["usedPercent"].as_f64().unwrap_or(0.) > 0. {
                next = next.min(at + 30000 + jitter(60000))
            }
        }
        let id = text(&r["id"]);
        let mut existing = self
            .due
            .iter()
            .filter(|(k, _)| k.as_str() != id)
            .map(|(_, t)| *t)
            .collect::<Vec<_>>();
        existing.sort();
        for at in existing {
            if (at - next).abs() < 300000 {
                next = at + 300000 + jitter(5000)
            }
        }
        self.due.insert(id.to_owned(), next);
    }
}
impl Core {
    pub fn stale(&mut self) -> Result<V> {
        if self.store.setting("autoRefreshQuota") == false || self.store.profile.isolated {
            return Ok(json!({"ran":false,"refreshed":0}));
        }
        for row in self.store.rows() {
            if row["needsReauth"] != true
                && ms() - time(&row["quotaSnapshot"]["checkedAt"]) >= 900000
            {
                self.schedule.push(text(&row["id"]), Job::Check)
            }
        }
        Ok(json!({"ran":true,"refreshed":0,"queued":self.schedule.queue.len()}))
    }
    pub fn revocation(&mut self) -> Result<()> {
        let home = &self.store.home;
        let file = home.join("auth.json");
        let a = self.store.current()?;
        let Some(i) = self.store.find(&a.key()) else {
            return Ok(());
        };
        if self.store.rows()[i]["needsReauth"] == true {
            return Ok(());
        }
        let since = chrono::DateTime::<chrono::Utc>::from(file.metadata()?.modified()?)
            .timestamp_millis()
            .max(ms() - 86400000);
        let db = data::readonly(&data::database(home, "logs")?)?;
        let mut stmt=db.prepare("SELECT ts,ts_nanos,target,feedback_log_body FROM logs WHERE ts>=? AND (target='feedback_tags' OR target LIKE 'codex_login%' OR target LIKE 'codex_core%' OR target LIKE 'codex_http_client%') AND (feedback_log_body LIKE '%auth_recovery_%' OR feedback_log_body LIKE '%refresh token%' OR feedback_log_body LIKE '%auth.openai.com/oauth/token status=200%') ORDER BY ts DESC,ts_nanos DESC,id DESC LIMIT 2000")?;
        let mut rows = stmt.query([since / 1000])?;
        let mut failed = 0;
        while let Some(row) = rows.next()? {
            let t = row.get::<_, i64>(0)? * 1000 + row.get::<_, i64>(1)? / 1000000;
            if t < since {
                break;
            }
            let target: String = row.get(2)?;
            let msg: String = row.get(3)?;
            if target == "feedback_tags"
                && msg.contains("auth_recovery_outcome=\"recovery_succeeded\"")
                || target.starts_with("codex_http_client")
                    && msg
                        .contains("method=POST url=https://auth.openai.com/oauth/token status=200")
            {
                break;
            }
            if permanent_login_failure(&target, &msg) {
                failed = t;
            }
        }
        if failed > 0 && self.store.current()?.raw == a.raw {
            self.store.edit(|idx| {
                let r = &mut idx["accounts"][i];
                r["needsReauth"] = json!(true);
                r["reauthReason"] = json!("官方已吊销此登录凭证，请在 Codex 中重新登录。");
                r["reauthMarkedAt"] = iso(failed);
                Ok(())
            })?;
            self.changed()
        }
        Ok(())
    }
    pub fn tick(&mut self, elapsed: i64) {
        let t = ms();
        if t >= self.schedule.tray_expiry.get() {
            let _ = self.menu();
        }
        if self.login.busy() && t >= self.login.deadline {
            self.end_login("error", "登录超时，请重试。")
        }
        if self.gravity_flow.check_timeout() {
            let _ = self.ui("emit", json!(["*","state:changed",{"scope":"gravity"}]));
        }
        if self.store.blocked || self.flush().is_err() {
            return;
        }
        let s = &mut self.schedule;
        if elapsed > 60000 {
            s.sync = t;
            s.keep = t + 90000;
            s.automatic = t + 30000 + jitter(60000)
        }
        if t >= s.sync {
            s.sync = t + 30000;
            s.sync_at = now();
            if self.store.sync(None).unwrap_or(false) {
                self.cache = None;
                self.changed()
            }
        }
        if t >= self.schedule.update {
            // Retry when a quiet launch later becomes visible.
            self.schedule.update = t + 15000;
            if ["main", "widget"]
                .iter()
                .any(|k| self.ui("visible", json!([k])).is_ok_and(|v| v == true))
            {
                self.schedule.update = t + 86400000;
                self.update(true, None)
            }
        }
        if t >= self.schedule.revocation {
            self.schedule.revocation = t + 90000;
            let _ = self.revocation();
        }
        if t >= self.schedule.recovery {
            if (self.store.setting("autoSwitchOnLimit") == true || self.recovery.manual())
                && !self.login.busy()
            {
                self.recover_tick()
            }
            self.schedule.recovery = ms() + if self.recovery.counting() { 500 } else { 3000 };
        }
        if !self.recovery.counting() {
            self.gravity_tick(elapsed);
        }
        if self.recovery.counting() {
            return;
        }
        if self.gravity_auto.counting() {
            return;
        }
        if t >= self.schedule.logs {
            self.schedule.logs = t + 30000;
            if self.quota(true).is_ok() {
                let _ = self.ui("emit", json!(["*","state:changed",{"scope":"quota"}]));
            }
        }
        let s = &mut self.schedule;
        let active = text(&self.store.index["activeAccountId"]);
        let auto = self.store.setting("autoRefreshQuota") != false;
        let keep = self.store.setting("tokenKeepAlive") != false;
        let desktop_due = cfg!(windows) && t >= s.desktop && !active.is_empty();
        if desktop_due {
            s.desktop = t + 30000;
            s.push(active, Job::Desktop)
        }
        if t >= s.keep || t >= s.subscription || t >= s.automatic || s.due.is_empty() {
            s.due.retain(|id, _| self.store.pos(id).is_ok());
            for r in self.store.rows() {
                if r["needsReauth"] == true {
                    continue;
                }
                let id = text(&r["id"]);
                if cfg!(windows) && t >= s.subscription {
                    s.push(id, Job::Subscription)
                }
                if keep && t >= s.keep && id != active {
                    s.push(id, Job::Keep)
                }
                if !s.due.contains_key(id) {
                    s.schedule(r, true)
                }
                if auto && t >= s.automatic && s.due.get(id).is_some_and(|d| *d <= t) {
                    s.push(id, Job::Check)
                }
            }
            if t >= s.keep {
                s.keep = t + 21600000;
                if keep {
                    s.keep_at = now()
                }
            }
            if t >= s.subscription {
                s.subscription = t + 3600000
            }
            if t >= s.automatic {
                s.automatic = t + 15000
            }
        }
        if t < s.space {
            return;
        }
        if t < s.backoff {
            // HTTP throttling does not apply to the read-only desktop pipe.
            // Leave any scheduled online check in the queue for later.
            if desktop_due {
                let id = active.to_owned();
                s.queue.retain(|(_, job)| *job != Job::Desktop);
                let _ = self.check(&id, Query::DesktopPoll);
            }
            return;
        }
        if let Some((id, job)) = s.queue.pop_front() {
            s.space = t + 3000 + jitter(5000);
            match job {
                Job::Desktop if id == active => {
                    let _ = self.check(&id, Query::DesktopPoll);
                }
                Job::Check if auto => {
                    let _ = self.check(&id, Query::Scheduled);
                    if let Ok(i) = self.store.pos(&id) {
                        self.schedule.schedule(&self.store.rows()[i], false);
                    }
                }
                Job::Keep if keep => {
                    let _ = self.online(&id, Query::KeepAlive);
                }
                Job::Subscription => {
                    let _ = self.subscription(&id);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_http_denial_is_not_proof_of_revocation() {
        assert!(!permanent_login_failure(
            "codex_login",
            "Failed to refresh token status=403"
        ));
        assert!(!permanent_login_failure(
            "codex_login",
            "Failed to refresh token status=400"
        ));
        assert!(permanent_login_failure(
            "codex_login",
            "Failed to refresh token status=400 invalid_grant"
        ));
    }

    #[test]
    fn online_checks_supersede_desktop_polls_in_either_order() {
        for order in [[Job::Desktop, Job::Check], [Job::Check, Job::Desktop]] {
            let mut schedule = Schedule::new();
            for job in order {
                schedule.push("active", job);
            }
            assert_eq!(schedule.queue.len(), 1);
            assert!(schedule.queue[0].1 == Job::Check);
        }
    }
}
