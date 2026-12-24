use crate::{
    auth::*,
    engine::Core,
    jobs::{self, BUSY},
    quota,
    store::{atomic, read},
    Result,
};
use serde_json::{json, Value as V};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
mod quota_first;
const PATH: &str = "auto-recovery.json";
const UNKNOWN: &str = "未能确认账号或任务状态，已暂缓自动切换。";
const NO_BACKUP: &str =
    "当前账号额度不足，未找到已确认可用的备用账号。本次续做已停止，请检查额度。";
const UNVERIFIED: &str = "未能核实候选账号的身份或额度，正在检查其他账号。";
const CHECK_NEXT: &str = "当前账号额度不足，正在查找下一个可用账号。";
const START_AGAIN: &str = "已换号，正在重试启动 Codex。";
const OPEN_CLIENT: &str = "已换号，未能自动启动 Codex。请打开桌面端，程序会继续核对原任务。";
const MANUAL: &str = "未能确认恢复结果，请在 Codex 检查任务。不会重复发送。";
struct Candidate {
    id: String,
    fingerprint: String,
    credit: V,
    remaining: Option<u8>,
}
struct Warning {
    source: String,
    // A quota-first countdown starts before querying any standby account.
    target: Option<Candidate>,
    batch: V,
    details: V,
    deadline: Option<Instant>,
    last: i64,
}
#[derive(Default)]
pub struct Recovery {
    pub journal: V,
    status: V,
    warning: Option<Warning>,
    generation: u64,
    retry: i64,
    // An unreadable live check is not proof of depletion. Cool it down
    // briefly so a broken candidate cannot monopolize every countdown.
    check_after: std::collections::HashMap<String, i64>,
    waiting_for_standby: Option<String>,
    #[cfg(test)]
    quotas: Option<V>,
    #[cfg(all(test, windows))]
    pub desktop: Option<crate::windows_bridge::SimulatedDesktop>,
}
impl Recovery {
    pub fn counting(&self) -> bool {
        self.warning.is_some()
    }
    pub fn manual(&self) -> bool {
        self.journal["pending"]["manual"] == true
    }
    pub fn status(&self, enabled: bool) -> V {
        if !enabled && self.status["manual"] != true {
            json!({"state":"disabled","message":"自动切换已关闭。"})
        } else if self.status.is_null() {
            json!({"state":"watching","message":"正在监听额度耗尽的任务。"})
        } else {
            self.status.clone()
        }
    }
}
// Jobs predate every fallback account's lastSwitchedAt. Keep the first
// cutoff and the visited accounts across restarts of the same recovery.
fn tried(p: &V, id: &str) -> bool {
    p["sourceId"] == id
        || p["targetId"] == id
        || p["attempted"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == id))
}

fn pending_switch(
    previous: &V,
    source: &str,
    target: &str,
    batch: &V,
    enabled: &V,
    cutoff: i64,
    used_reset: bool,
) -> V {
    let mut attempted = previous["attempted"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for id in [previous["sourceId"].as_str(), Some(source)]
        .into_iter()
        .flatten()
    {
        if !attempted.iter().any(|v| v == id) {
            attempted.push(json!(id));
        }
    }
    let attention = previous["attention"] == true
        || previous["jobs"].as_array().is_some_and(|jobs| {
            jobs.iter()
                .any(|j| j["phase"] != "done" && j["phase"] != "waiting")
        });
    // Keep the original time boundary and one-shot authorization on every hop.
    let manual = previous["manual"] == true;
    let enabled = if manual {
        &previous["enabledAt"]
    } else {
        enabled
    };
    json!({
        "stage": "switching", "enabledAt": enabled, "cutoff": cutoff, "manual": manual,
        "sourceId": source, "targetId": target, "createdAt": ms(), "jobs": batch,
        "attempted": attempted, "usedReset": used_reset || previous["usedReset"] == true,
        "navigationAttempted": previous["navigationAttempted"] == true, "attention": attention
    })
}

fn manual_jobs(jobs: Vec<V>, handled: &V) -> Vec<V> {
    jobs.into_iter()
        .filter(|j| {
            j["switchOnly"] != true
                && j["phase"] == "waiting"
                && !handled
                    .as_array()
                    .is_some_and(|items| items.contains(&json!(jobs::id(j))))
        })
        .collect()
}

fn stopped_sleep(job: &V, turn: &V, goal: Option<&V>) -> bool {
    job["sleepUntil"].is_i64()
        && turn["id"] == job["turnId"]
        && turn["status"] == "interrupted"
        && goal.is_none()
}

fn fallback_jobs(p: &V, q: &V) -> Option<V> {
    if quota_first::resume_available(p, q) != Some(false) {
        return None;
    }
    let jobs: Vec<_> = p["jobs"]
        .as_array()?
        .iter()
        .filter(|j| j["phase"] == "waiting" && j["switchOnly"] != true)
        .cloned()
        .collect();
    (!jobs.is_empty()).then_some(V::Array(jobs))
}

fn windows(q: &V) -> impl Iterator<Item = &V> {
    std::iter::once(q)
        .chain(q["additional"].as_array().into_iter().flatten())
        .flat_map(|b| [&b["session"], &b["weekly"]])
        .filter(|w| w.is_object())
}
fn minimum_remaining(q: &V) -> Option<u8> {
    windows(q)
        .filter_map(|w| w["usedPercent"].as_f64())
        .map(|used| (100. - used).floor().clamp(0., 100.) as u8)
        .min()
}
fn tier(row: &V) -> u8 {
    let q = &row["quotaSnapshot"];
    let mut p = plan(&row["identity"]);
    if p.is_empty() {
        p = plan(q)
    }
    match p.as_str() {
        "plus" => 0,
        "business" if q["session"]["windowMinutes"].as_f64() == Some(300.) => 1,
        "business"
            if q.get("session") == Some(&V::Null)
                && q["weekly"]["windowMinutes"].as_f64().unwrap_or(0.) >= 10080. =>
        {
            2
        }
        "business" => 3,
        _ => 4,
    }
}
fn retry_at(q: &V) -> i64 {
    let depleted = windows(q).any(|w| w["usedPercent"].as_f64().unwrap_or(0.) >= 98.);
    windows(q)
        .filter(|w| !depleted || w["usedPercent"].as_f64().unwrap_or(0.) >= 98.)
        .filter_map(|w| w["resetsAt"].as_f64())
        .map(|t| (t * 1000.) as i64)
        .filter(|t| *t > ms())
        .max()
        .unwrap_or(ms() + 1800000)
}
fn excluded(row: &V, record: &V) -> bool {
    let q = &row["quotaSnapshot"];
    let confirmed = record["confirmedAt"].as_i64().unwrap_or(0);
    if confirmed > 0 && time(&q["checkedAt"]) > confirmed && quota::available(q) == Some(true) {
        return false;
    }
    record
        .as_i64()
        .or_else(|| record["retryAt"].as_i64())
        .unwrap_or(confirmed.saturating_add(1800000))
        > ms()
}
fn remember(j: &mut V, batch: &V) -> Result<()> {
    let ids = j["handled"].as_array_mut().ok_or(UNKNOWN)?;
    for job in batch.as_array().ok_or(UNKNOWN)? {
        let id = json!(jobs::id(job));
        if !ids.contains(&id) {
            ids.push(id)
        }
    }
    ids.drain(..ids.len().saturating_sub(1000));
    Ok(())
}
fn parse(s: Option<String>) -> Result<V> {
    let Some(s) = s else {
        return Ok(json!({"version":2,"handled":[],"excluded":{},"pending":null}));
    };
    let mut v: V = serde_json::from_str(&s)?;
    if !matches!(v["version"].as_i64(), Some(1 | 2))
        || !v["handled"]
            .as_array()
            .is_some_and(|a| a.iter().all(V::is_string))
        || !v["excluded"].is_object()
    {
        return Err(UNKNOWN.into());
    }
    let p = &v["pending"];
    if !p.is_null()
        && (!p.is_object()
            || !p["jobs"].as_array().is_some_and(|a| {
                (p["quotaFirst"] == true
                    && p["manual"] != true
                    && a.is_empty()
                    && p["sourceId"].is_string()
                    && p["targetId"].is_string()
                    && p["cutoff"].is_i64())
                    || !a.is_empty()
                        && a.iter()
                            .all(|j| j["threadId"].is_string() && j["turnId"].is_string())
            }))
    {
        return Err(UNKNOWN.into());
    }
    v["version"] = json!(2);
    Ok(v)
}
impl Core {
    fn status(&mut self, state: &str, message: &str) {
        if self.recovery.status["state"] != state || self.recovery.status["message"] != message {
            self.recovery.status = json!({"state":state,"message":message,"updatedAt":now()});
            let _ = self.ui(
                "emit",
                json!(["*","state:changed",{"scope":"recovery","state":state,"message":message}]),
            );
        }
    }
    pub fn load_recovery(&mut self) -> Result<()> {
        match read(&self.store.root.join(PATH)).and_then(parse) {
            Ok(j) => {
                self.recovery.journal = j;
                self.recovery.generation = self.signal.load(Ordering::SeqCst);
                // A one-shot manual request is never replayed on application startup.
                if self.recovery.manual() || self.store.setting("autoSwitchOnLimit") != true {
                    self.invalidate()?
                }
            }
            Err(_) => self.status("attention", "自动恢复记录损坏，已暂停自动切换。"),
        }
        Ok(())
    }
    fn persist(&self) -> Result<()> {
        self.store.writable()?;
        atomic(
            &self.store.root.join(PATH),
            &self.recovery.journal.to_string(),
        )
    }
    pub fn invalidate(&mut self) -> Result<()> {
        if self.recovery.warning.take().is_some() {
            let _ = self.ui("destroy", json!([]));
        }
        self.recovery.retry = 0;
        self.recovery.waiting_for_standby = None;
        if !self.recovery.journal["pending"].is_null() {
            self.recovery.journal["pending"] = V::Null;
            self.persist()?
        }
        if !self.recovery.journal.is_null() {
            self.recovery.status = V::Null
        }
        Ok(())
    }
    pub fn ready_countdown(&mut self) -> Result<V> {
        let Some(w) = &mut self.recovery.warning else {
            return Ok(V::Null);
        };
        let show = w.deadline.is_none();
        if show {
            w.deadline = Some(
                Instant::now() + Duration::from_secs(w.details["seconds"].as_u64().unwrap_or(5)),
            );
            w.last = ms()
        }
        let details = w.details.clone();
        if show {
            self.ui("show", json!([]))?;
        }
        Ok(details)
    }
    pub fn cancel_countdown(&mut self) -> Result<V> {
        let Some(w) = self.recovery.warning.take() else {
            return Ok(json!(false));
        };
        let _ = self.ui("destroy", json!([]));
        remember(&mut self.recovery.journal, &w.batch)?;
        if w.details["quotaFirst"] == true {
            // A still-empty account must not immediately reopen the popup.
            self.recovery.journal["dismissedLimit"] = self.limit_key(&w.source)?;
        }
        self.recovery.waiting_for_standby = None;
        self.recovery.journal["pending"] = V::Null;
        self.persist()?;
        self.status("watching", "已取消本次自动切换。");
        Ok(json!(true))
    }
    pub fn assert_active(&self, id: &str) -> Result<()> {
        self.store.writable()?;
        if self.store.profile.isolated
            || (!self.recovery.manual() && self.store.setting("autoSwitchOnLimit") != true)
            || self.signal.load(Ordering::SeqCst) != self.recovery.generation
            || self.store.index["activeAccountId"] != id
            || self.store.current()?.key()
                != key(&self.store.rows()[self.store.pos(id)?]["identity"])
        {
            return Err(UNKNOWN.into());
        }
        Ok(())
    }
    fn cutoff(&self) -> Result<i64> {
        if self.recovery.manual() {
            return self.recovery.journal["pending"]["cutoff"]
                .as_i64()
                .ok_or_else(|| UNKNOWN.into());
        }
        let i = self.store.pos(text(&self.store.index["activeAccountId"]))?;
        let enabled = self
            .store
            .setting("autoSwitchEnabledAt")
            .as_i64()
            .filter(|s| *s > 0)
            .ok_or(UNKNOWN)?;
        let p = &self.recovery.journal["pending"];
        let since = if p.is_null() {
            time(&self.store.rows()[i]["lastSwitchedAt"])
        } else {
            p["cutoff"].as_i64().unwrap_or(enabled)
        };
        Ok(enabled.max(since))
    }
    pub fn validate_batch(&self, batch: &V) -> Result<()> {
        let fresh = self.scan_jobs(self.cutoff()?, jobs::Scan::Verify(batch))?;
        self.check_batch(batch, &fresh)
    }
    fn check_batch(&self, batch: &V, fresh: &[V]) -> Result<()> {
        // An active goal between turns may appear as an idle thread.
        if jobs::goals(&self.store.home)?
            .values()
            .any(|g| g["status"] == "active" && !fresh.iter().any(|j| j["goal"] == *g))
        {
            return Err(BUSY.into());
        }
        let jobs = batch.as_array().filter(|a| !a.is_empty()).ok_or(BUSY)?;
        // A new sleeper during the countdown must never be left behind.
        if fresh
            .iter()
            .any(|j| j["sleepUntil"].is_number() && !jobs.contains(j))
        {
            return Err(BUSY.into());
        }
        for j in jobs {
            if fresh.contains(j) {
                continue;
            }
            // On a fallback switch the first restart already stopped this sleep.
            let p = &self.recovery.journal["pending"];
            if j["sleepUntil"].is_number()
                && (p["stage"] == "switched"
                    || p["attempted"].as_array().is_some_and(|a| a.len() > 1))
                && p["jobs"].as_array().is_some_and(|a| a.contains(j))
                && stopped_sleep(
                    j,
                    &self.read_turn(text(&j["threadId"]))?,
                    jobs::goals(&self.store.home)?.get(text(&j["threadId"])),
                )
            {
                continue;
            }
            return Err(BUSY.into());
        }
        Ok(())
    }
    fn recovery_quota(&mut self, id: &str) -> Result<V> {
        #[cfg(test)]
        if let Some(values) = &self.recovery.quotas {
            return Ok(values[id].clone());
        }
        self.online(id, crate::online::Query::Recovery)
    }
    fn confirm_source(&mut self, id: &str, batch: &V, spend: bool) -> Result<()> {
        self.assert_active(id)?;
        // authRevoked belongs to the original account only. The next
        // switch always requires fresh evidence on the current account.
        if self.recovery.journal["pending"]["stage"] == "switched" {
            let q = self.recovery_quota(id)?;
            if quota::available(&q) != Some(false) {
                return Err(UNKNOWN.into());
            }
            return self.assert_active(id);
        }
        let jobs = batch.as_array().ok_or(BUSY)?;
        if jobs.iter().any(|j| j["authRevoked"] == true) {
            let i = self.store.pos(id)?;
            if self.store.rows()[i]["needsReauth"] != true {
                let _ = self.recovery_quota(id);
            }
            if self.store.rows()[i]["needsReauth"] == true || cfg!(windows) && !spend {
                return Ok(());
            }
            return Err(UNKNOWN.into());
        }
        let q = match self.recovery_quota(id) {
            Ok(q) => q,
            Err(_) if cfg!(windows) && !spend => return Ok(()),
            Err(e) => return Err(e),
        };
        let exhausted = q["allowed"] == false
            || q["limitReached"] == true
            || windows(&q).any(|w| {
                w["usedPercent"].as_f64() == Some(100.)
                    && w["resetsAt"].as_f64().unwrap_or(0.) * 1000. > ms() as f64
            });
        if quota::available(&q) != Some(false)
            || jobs.iter().any(|j| j["switchOnly"] == true) && !exhausted
        {
            return Err(UNKNOWN.into());
        }
        Ok(())
    }
    fn candidate(&mut self, source: &str) -> Result<Option<Candidate>> {
        let now = ms();
        self.recovery.check_after.retain(|_, until| *until > now);
        // An explicit manual resume authorizes fallback for this batch only.
        // It never grants permission to spend a reset credit.
        let allow_reset = !self.quota_first_enabled()
            && !self.recovery.manual()
            && cfg!(windows)
            && self.store.setting("autoResetOnWeeklyLimit") == true;
        let mut rows = vec![];
        let mut seen = std::collections::HashSet::new();
        for (position, row) in self.store.rows().iter().enumerate() {
            let id = text(&row["id"]);
            if id.is_empty()
                || id == source
                || !seen.insert(id)
                || tried(&self.recovery.journal["pending"], id)
                || row["needsReauth"] == true
                || self.recovery.check_after.contains_key(id)
                || row["onlineQuotaStatus"]["retryAt"]
                    .as_i64()
                    .unwrap_or_default()
                    > now
            {
                continue;
            }
            let q = &row["quotaSnapshot"];
            let record = &self.recovery.journal["excluded"][id];
            let recently_empty = excluded(row, record);
            let cached = quota::available(q);
            let depleted = cached == Some(false);
            // Avoid polling a recently exhausted account continuously. Once
            // the evidence ages, put it at the tail for a new live check:
            // credits and limits can change before the estimated reset.
            if recently_empty && record["confirmedAt"].as_i64().unwrap_or_default() > now - 300_000
                || depleted && !allow_reset && time(&q["checkedAt"]) > now - 300_000
            {
                continue;
            }
            let rank = if recently_empty || depleted {
                2
            } else if cached.is_none() {
                1
            } else {
                0
            };
            let next = windows(q)
                .filter_map(|w| w["resetsAt"].as_f64().map(|v| v as i64))
                .filter(|s| *s > now / 1000)
                .min()
                .unwrap_or(i64::MAX);
            let used = windows(q)
                .filter_map(|w| w["usedPercent"].as_f64().map(|v| (v * 100.) as i64))
                .max()
                .unwrap_or(10001);
            rows.push((rank, tier(row), used, next, position, id.to_owned()))
        }
        rows.sort();
        let mut credits = vec![];
        let unresolved = !allow_reset
            || self.recovery.journal["pending"]["usedReset"] == true
            || self.store.rows().iter().any(|r| {
                !r["autoResetAttempt"].is_null()
                    && !matches!(
                        text(&r["autoResetAttempt"]["status"]),
                        "verified" | "not-sent"
                    )
            });
        for (_, priority, _, _, _, id) in rows {
            self.assert_active(source)?;
            let Ok(q) = self.recovery_quota(&id) else {
                continue;
            };
            let fingerprint = text(&q["authFingerprint"]).to_owned();
            if quota::available(&q) == Some(true) {
                return Ok(Some(Candidate {
                    id,
                    fingerprint,
                    credit: V::Null,
                    remaining: minimum_remaining(&q),
                }));
            }
            if unresolved {
                continue;
            }
            if let Ok(card) = self.card(&id, &q) {
                credits.push((priority, card["expires"].as_i64(), id, fingerprint, card))
            }
        }
        Ok(credits
            .into_iter()
            .min_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)))
            .map(|(_, _, id, fingerprint, credit)| Candidate {
                id,
                fingerprint,
                credit,
                remaining: None,
            }))
    }
    fn watch(&mut self) -> Result<()> {
        self.recovery.generation = self.signal.load(Ordering::SeqCst);
        let source = text(&self.store.index["activeAccountId"]).to_string();
        if source.is_empty() {
            return Ok(());
        }
        if self.quota_first_enabled() && self.watch_quota(&source)? {
            return Ok(());
        }
        let mut list = self.scan_jobs(self.cutoff()?, jobs::Scan::Automatic)?;
        if self.quota_first_enabled() {
            // Only explicit sign-in failures use the protected task-based
            // path. A near-empty estimate is not a confirmed exhaustion.
            list.retain(|job| job["authRevoked"] == true);
        }
        list.retain(|j| {
            !self.recovery.journal["handled"]
                .as_array()
                .is_some_and(|items| items.contains(&json!(jobs::id(j))))
        });
        if list.is_empty() {
            if self.recovery.status["state"] == "waiting" {
                self.status("watching", "正在监听额度耗尽的任务。")
            }
            return Ok(());
        }
        // Windows resumes a single verified task. The desktop scan orders
        // by interruption time, not by the sidebar or the account position.
        #[cfg(windows)]
        list.truncate(1);
        if list.iter().any(|j| j["switchOnly"] != true) {
            list.retain(|j| j["switchOnly"] != true)
        } else {
            list.truncate(1)
        }
        let mut batch = V::Array(list);
        let fresh = self.scan_jobs(self.cutoff()?, jobs::Scan::Verify(&batch))?;
        // A timer accompanies an independently triggered switch, never starts one.
        batch.as_array_mut().ok_or(BUSY)?.extend(
            fresh
                .iter()
                .filter(|j| j["sleepUntil"].is_number())
                .cloned(),
        );
        // Check the whole desktop before querying accounts, then again after
        // network activity, before switching and immediately before exit.
        self.check_batch(&batch, &fresh)?;
        self.confirm_source(&source, &batch, false)?;
        self.warn_switch(source, batch)
    }
    fn warn_switch(&mut self, source: String, batch: V) -> Result<()> {
        #[cfg(windows)]
        self.check_recovery_restart()?;
        let fallback = !self.recovery.journal["pending"].is_null();
        let revoked = !fallback
            && batch
                .as_array()
                .is_some_and(|a| a.iter().any(|j| j["authRevoked"] == true));
        if fallback {
            self.assert_active(&source)?;
            self.validate_batch(&batch)?;
            self.status("checking", CHECK_NEXT);
        }
        let Some(target) = self.candidate(&source)? else {
            self.assert_active(&source)?;
            if self.recovery.manual() {
                self.invalidate()?;
                self.status("attention", NO_BACKUP);
                return Ok(());
            }
            self.recovery.retry = ms() + 60000;
            self.status(
                "waiting",
                if fallback {
                    "备用账号的实际额度仍不可用，等待账号额度恢复后重试。"
                } else {
                    "暂无已核实有额度的备用账号。保留中断任务，1 分钟后重新检查。"
                },
            );
            return Ok(());
        };
        self.assert_active(&source)?;
        self.validate_batch(&batch)?;
        let seconds = self.countdown_seconds(!target.credit.is_null());
        if self.gravity_auto.counting() {
            return Ok(());
        }
        let details = json!({
            "provider":"codex",
            "targetLabel":self.store.rows()[self.store.pos(&target.id)?]["displayName"],
            "remainingPercent":target.remaining,
            "taskCount":batch.as_array().map_or(0,|a|a.iter().filter(|j|j["switchOnly"]!=true).count()),
            "usesReset":!target.credit.is_null(), "authRevoked":revoked, "seconds":seconds,
            "fallback":fallback, "manual":self.recovery.manual(), "recent":cfg!(windows)
        });
        let warning = Warning {
            source,
            target: Some(target),
            batch,
            details,
            deadline: None,
            last: ms(),
        };
        if seconds == 0 {
            return self.finish_warning(warning);
        }
        self.ui("countdown", json!([]))?;
        self.recovery.warning = Some(warning);
        self.status(
            "countdown",
            if fallback {
                "当前账号额度不足，即将切换到下一个账号。可在倒计时窗口取消。"
            } else {
                "即将切换账号，可在倒计时窗口取消。"
            },
        );
        Ok(())
    }
    // A delayed WebView or a sleeping PC did not receive a full visible
    // countdown. Retry only automatic work, never replay a manual opt-in.
    fn defer_countdown(&mut self) -> Result<()> {
        if self.recovery.manual() {
            self.cancel_countdown()?;
        } else if self.recovery.warning.take().is_some() {
            let _ = self.ui("destroy", json!([]));
            self.recovery.retry = ms() + 10_000;
            self.status(
                "waiting",
                "倒计时显示中断。将在重新核实任务和额度后再次倒计时。",
            );
        }
        Ok(())
    }

    fn defer_candidate(&mut self, id: &str, message: &str) -> Result<()> {
        self.recovery
            .check_after
            .insert(id.to_owned(), ms() + 60_000);
        if self.recovery.journal["pending"]["stage"] == "switched" {
            self.recovery.journal["pending"]["createdAt"] = json!(ms());
            self.persist()?;
        }
        self.status("checking", message);
        Ok(())
    }

    fn countdown(&mut self) -> Result<()> {
        let w = self.recovery.warning.as_mut().ok_or(UNKNOWN)?;
        let gap = ms() - w.last;
        let Some(deadline) = w.deadline else {
            if gap > 10000 {
                self.defer_countdown()?;
            }
            return Ok(());
        };
        if !(0..=5000).contains(&gap) {
            self.defer_countdown()?;
            return Ok(());
        }
        w.last = ms();
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64()
            .ceil() as u64;
        w.details["seconds"] = json!(left);
        let details = w.details.clone();
        if self.ui("visible", json!(["countdown"]))? != true {
            self.defer_countdown()?;
            return Ok(());
        }
        if left > 0 {
            self.ui(
                "emit",
                json!(["countdown", "recovery-countdown:changed", details]),
            )?;
            return Ok(());
        }
        let warning = self.recovery.warning.take().ok_or(UNKNOWN)?;
        self.ui("destroy", json!([]))?;
        self.finish_warning(warning)
    }

    fn finish_warning(&mut self, warning: Warning) -> Result<()> {
        let Warning {
            source,
            target,
            batch,
            details,
            ..
        } = warning;
        if details["quotaFirst"] == true {
            return self.finish_quota_switch(&source, batch);
        }
        let target = target.ok_or(UNKNOWN)?;
        self.confirm_source(&source, &batch, !target.credit.is_null())?;
        self.validate_batch(&batch)?;
        let id = &target.id;
        let Ok(mut q) = self.recovery_quota(id) else {
            self.assert_active(&source)?;
            return self.defer_candidate(id, UNVERIFIED);
        };
        if q["authFingerprint"] != target.fingerprint || quota::available(&q).is_none() {
            self.assert_active(&source)?;
            return self.defer_candidate(id, UNVERIFIED);
        }
        if self.recovery.manual() && !target.credit.is_null() {
            return Err(UNKNOWN.into());
        }
        if target.credit.is_null() && quota::available(&q) == Some(false) {
            // The candidate ran out during the countdown. Do not restart
            // Codex for a known-empty account. Let the old window close
            // before the next tick opens another cancellable countdown.
            self.assert_active(&source)?;
            self.recovery.journal["excluded"][id] =
                json!({"confirmedAt":ms(),"retryAt":retry_at(&q)});
            self.persist()?;
            return self.defer_candidate(id, "候选账号额度已不足，正在检查其他账号。");
        }
        #[cfg(windows)]
        self.check_recovery_restart()?;
        let use_reset = quota::available(&q) != Some(true) && !target.credit.is_null();
        if use_reset {
            if !self.recovery.journal["pending"].is_null() {
                self.recovery.journal["pending"]["usedReset"] = json!(true);
                self.persist()?;
            }
            self.redeem(id, &q, &target.credit, &source, &batch)?;
            q = self.recovery_quota(id)?;
        }
        if quota::available(&q) != Some(true)
            || q["authFingerprint"] != target.fingerprint
            || hash(&self.store.saved(id)?.raw) != target.fingerprint
        {
            return Err(UNKNOWN.into());
        }
        self.assert_active(&source)?;
        self.validate_batch(&batch)?;
        let retry = retry_at(&self.store.rows()[self.store.pos(&source)?]["quotaSnapshot"]);
        self.commit_recovery(&source, id, &batch, retry, use_reset, false)
    }

    fn commit_recovery(
        &mut self,
        source: &str,
        id: &str,
        batch: &V,
        retry: i64,
        use_reset: bool,
        quota_first: bool,
    ) -> Result<()> {
        let cutoff = self.cutoff()?;
        let previous = self.recovery.journal.clone();
        let j = &mut self.recovery.journal;
        j["pending"] = pending_switch(
            &j["pending"],
            source,
            id,
            batch,
            self.store.setting("autoSwitchEnabledAt"),
            cutoff,
            use_reset,
        );
        if quota_first {
            j["pending"]["quotaFirst"] = json!(true);
            j["pending"]["closedAt"] = previous["pending"]["closedAt"].clone();
        }
        remember(j, batch)?;
        j["excluded"][source] = json!({"confirmedAt":ms(),"retryAt":retry});
        self.persist()?;
        if let Err(e) = self.restart_for_recovery(id) {
            // A conflict can appear after the countdown. If closing has not
            // started, put the original batch back instead of losing the job
            // to the crash-safe "switching" marker and its handled IDs.
            if (e.code == "RECOVERY_WAIT" || e.message == BUSY)
                && self.store.index["activeAccountId"] == source
            {
                self.recovery.journal = previous;
                self.persist()?;
            }
            return Err(e);
        }
        self.persist()?;
        Ok(())
    }

    fn restart_for_recovery(&mut self, target: &str) -> Result<()> {
        self.status("switching", "正在关闭 Codex，确认退出后换号并重启。");
        let retry = match self.switch(target, true, true) {
            Ok(true) => false,
            Ok(false) => return Err(BUSY.into()),
            Err(e) if e.code == "CLIENT_START" && self.store.index["activeAccountId"] == target => {
                true
            }
            Err(e) => return Err(e),
        };
        let p = &mut self.recovery.journal["pending"];
        p["stage"] = json!("switched");
        p["createdAt"] = json!(ms());
        if p["quotaFirst"] == true && p["closedAt"].is_null() {
            // Bound post-restart discovery to the previous login, even
            // through further switches when a standby also proves empty.
            let i = self.store.pos(target)?;
            p["closedAt"] = json!(time(&self.store.rows()[i]["lastSwitchedAt"]));
        }
        if retry {
            p["retryLaunch"] = json!(true);
        }
        self.status(
            "resuming",
            if retry {
                START_AGAIN
            } else {
                "已切换账号，正在核对原任务。"
            },
        );
        Ok(())
    }
    // The chosen account is tried first. Each subsequent switch needs a
    // verified quota failure, a fresh candidate and a cancellable countdown.
    pub fn switch_and_resume(&mut self, target: &str) -> Result<bool> {
        if self.store.profile.isolated || self.login.busy() || self.recovery.journal.is_null() {
            return Err(UNKNOWN.into());
        }
        let source = text(&self.store.index["activeAccountId"]).to_owned();
        let i = self.store.pos(&source)?;
        let dest = &self.store.rows()[self.store.pos(target)?];
        if target == source
            || dest["needsReauth"] == true
            || self.store.current()?.key() != key(&self.store.rows()[i]["identity"])
        {
            return Err(UNKNOWN.into());
        }
        self.recovery.generation = self.signal.load(Ordering::SeqCst);
        let cutoff = time(&self.store.rows()[i]["lastSwitchedAt"]).max(ms() - 30 * 60_000);
        let jobs = manual_jobs(
            self.scan_jobs(cutoff, jobs::Scan::Manual)?,
            &self.recovery.journal["handled"],
        );
        if jobs.is_empty() {
            if !self.confirm(
                self.tr("没有找到可续做的任务。", "No eligible tasks found."),
                if cfg!(windows) {
                    self.tr("“最近”第一条本机 Codex 任务没有符合条件的中断。是否只切换并重启 Codex？",
                            "The first local Codex task in Recent has no eligible interruption. Switch and restart Codex only?")
                } else {
                    self.tr("最近 30 分钟内没有可恢复的额度或登录中断。是否只切换并重启 Codex？",
                            "No eligible quota or sign-in failures in the last 30 minutes. Switch and restart Codex only?")
                },
                self.tr("仅切换", "Switch only"),
            )? { return Ok(false); }
            return self.switch(target, true, false);
        }
        #[cfg(windows)]
        self.check_recovery_restart()?;
        let name = text(&dest["displayName"]);
        let message = if self.store.setting("language") == "en" {
            format!("Switch to {name} and resume {} task(s)?", jobs.len())
        } else {
            format!("切换到 {name} 并继续 {} 个任务？", jobs.len())
        };
        if !self.confirm(&message,
            self.tr("将重启 Codex 并在原会话中继续任务。若新账号额度不足，将倒计时切换到其他可用账号，可随时取消倒计时。请确认备用账号可以访问这些任务的上下文。本次不使用重置卡。",
                    "Codex will restart and resume in the original threads. If quota is insufficient, another verified account will be selected after a cancellable countdown. Confirm that standby accounts may access these threads. No reset credits will be used."),
            self.tr("切换并续做", "Switch and resume"))? {
            return Ok(false);
        }
        let batch = V::Array(jobs);
        let mut pending = pending_switch(
            &V::Null,
            &source,
            target,
            &batch,
            &json!(cutoff),
            cutoff,
            false,
        );
        pending["manual"] = json!(true);
        self.recovery.journal["pending"] = pending;
        let result = (|| {
            self.assert_active(&source)?;
            // automatic_stop validates all turns again before closing the client.
            self.restart_for_recovery(target)?;
            let mut next = self.recovery.journal.clone();
            remember(&mut next, &batch)?;
            atomic(&self.store.root.join(PATH), &next.to_string())?;
            self.recovery.journal = next;
            self.recovery.status["manual"] = json!(true);
            Ok(true)
        })();
        if result.is_err() {
            self.recovery.journal["pending"] = V::Null;
        }
        result
    }

    // A changed turn alone does not prove the desktop accepted our prompt.
    // Only a new, attributable quota rejection can become a new waiting job.
    fn quota_rejection(&self, job: &V, turn: &V) -> Result<Option<V>> {
        let Some(sent_at) = job["sentAt"].as_i64().filter(|t| *t > 0) else {
            return Ok(None);
        };
        if job["phase"] != "sent" || turn["status"] != "failed" {
            return Ok(None);
        }
        let thread = text(&job["threadId"]);
        // Some desktop versions expose only whole seconds.
        let since = sent_at / 1000 * 1000;
        let Some(failure) = jobs::from_turn(thread, turn, &V::Null, false, since) else {
            return Ok(None);
        };
        if failure["authRevoked"] == true || !self.confirmed(job, turn)? {
            return Ok(None);
        }
        let goals = jobs::goals(&self.store.home)?;
        let current = goals.get(thread).unwrap_or(&V::Null);
        if job["goal"].is_null() != current.is_null() || !same_goal(&job["goal"], Some(current)) {
            return Ok(None);
        }
        let retry = jobs::from_turn(thread, turn, current, false, since).filter(|j| {
            !self.recovery.journal["handled"]
                .as_array()
                .is_some_and(|items| items.contains(&json!(jobs::id(j))))
        });
        Ok(retry)
    }

    fn resume(&mut self) -> Result<()> {
        let p = self.recovery.journal["pending"].clone();
        let id = text(&p["targetId"]);
        if p["stage"] != "switched"
            || (p["manual"] != true && p["enabledAt"] != *self.store.setting("autoSwitchEnabledAt"))
            || self.store.index["activeAccountId"] != id
            || !(0..=120000).contains(&ms().saturating_sub(p["createdAt"].as_i64().unwrap_or(0)))
        {
            self.invalidate()?;
            self.status("attention", MANUAL);
            return Ok(());
        }
        self.assert_active(id)?;
        if p["retryLaunch"] == true {
            // Only an explicit launch failure is retried. A slow client or
            // an existing writer must never cause a duplicate desktop.
            self.recovery.journal["pending"]["retryLaunch"] = json!(false);
            self.persist()?;
            if self.stopped().is_ok() {
                self.assert_active(id)?;
                if self.start_client().is_err() {
                    self.recovery.journal["pending"]["launchFailed"] = json!(true);
                    self.persist()?;
                    return Err(crate::Fail::new("RECOVERY_WAIT", OPEN_CLIENT));
                }
                self.status("resuming", "已切换账号，正在核对原任务。");
                return Ok(());
            }
        }
        if p["launchFailed"] == true && self.stopped().is_ok() {
            return Err(crate::Fail::new("RECOVERY_WAIT", OPEN_CLIENT));
        }
        let list = p["jobs"].as_array().ok_or(UNKNOWN)?;
        if p["quotaFirst"] == true && list.is_empty() {
            return self.after_quota_switch(&p);
        }
        let Some(i) = list
            .iter()
            .position(|j| !matches!(text(&j["phase"]), "done" | "skipped" | "uncertain"))
        else {
            self.invalidate()?;
            if p["attention"] == true || list.iter().any(|j| j["phase"] != "done") {
                self.status("attention", MANUAL)
            } else {
                self.status("resumed", "已切换账号并确认恢复任务。")
            }
            return Ok(());
        };
        let j = &list[i];
        let thread = text(&j["threadId"]);
        let phase = text(&j["phase"]);
        if phase == "waiting" {
            let q = self.resume_limits(id, &p)?;
            self.assert_active(id)?;
            if let Some(batch) = fallback_jobs(&p, &q) {
                if !excluded(
                    &self.store.rows()[self.store.pos(id)?],
                    &self.recovery.journal["excluded"][id],
                ) {
                    self.recovery.journal["excluded"][id] =
                        json!({"confirmedAt":ms(),"retryAt":retry_at(&q)});
                    self.persist()?;
                }
                if p["quotaFirst"] == true && self.quota_first_enabled() {
                    return self.begin_quota_switch(id, batch);
                }
                return self.warn_switch(id.to_owned(), batch);
            }
            if quota_first::resume_available(&p, &q) != Some(true) {
                return Err(UNKNOWN.into());
            }
            #[cfg(windows)]
            if j["switchOnly"] != true && p["rejectedTurn"] != jobs::id(j) && p["openedOn"] != id {
                // Pin the destination before sending anything. Opening a
                // lazy-loaded thread can take a tick. Its turn is re-read
                // and compared immediately below, then again before sending.
                self.navigate(thread, false)?;
                self.assert_active(id)?;
                self.recovery.journal["pending"]["navigationAttempted"] = json!(true);
                self.recovery.journal["pending"]["openedOn"] = json!(id);
                self.persist()?;
                self.status("resuming", "已打开原任务，正在核对会话和续做条件。");
            }
        }
        let sent = matches!(phase, "sent" | "sending");
        #[cfg(windows)]
        let turn = if sent {
            self.read_receipt(j)?
        } else {
            self.read_turn(thread)?
        };
        #[cfg(not(windows))]
        let turn = self.read_turn(thread)?;
        // Keep observing the first seconds of a confirmed live turn to catch
        // an immediate quota rejection. Long tasks need not finish to count
        // as resumed. Never issue a second prompt while awaiting a receipt.
        #[cfg(windows)]
        if sent
            && turn["status"] == "inProgress"
            && ms().saturating_sub(j["sentAt"].as_i64().unwrap_or_default()) < 15000
        {
            self.status("resuming", "续做指令已送达，原任务正在运行。");
            return Ok(());
        }
        let mut navigate = false;
        let next = if turn["id"] != j["turnId"] {
            if !sent {
                "skipped"
            } else if matches!(text(&turn["status"]), "failed" | "interrupted") {
                if let Some(retry) = self.quota_rejection(j, &turn)? {
                    let q = self.resume_limits(id, &p)?;
                    self.assert_active(id)?;
                    if quota_first::resume_available(&p, &q) == Some(false) {
                        let mut updated = self.recovery.journal.clone();
                        remember(&mut updated, &json!([retry]))?;
                        updated["pending"]["rejectedTurn"] = json!(jobs::id(&retry));
                        updated["pending"]["jobs"][i] = retry;
                        atomic(&self.store.root.join(PATH), &updated.to_string())?;
                        self.recovery.journal = updated;
                        self.status("checking", CHECK_NEXT);
                        return Ok(());
                    }
                }
                "uncertain"
            } else if self.confirmed(j, &turn)?
                && same_goal(&j["goal"], jobs::goals(&self.store.home)?.get(thread))
            {
                navigate = p["navigationAttempted"] != true;
                "done"
            } else {
                "uncertain"
            }
        } else if sent {
            if ms().saturating_sub(j["sentAt"].as_i64().unwrap_or(0)) < 60000 {
                return Ok(());
            }
            "uncertain"
        } else if phase != "waiting" || p["rejectedTurn"] == jobs::id(j) {
            // Do not resend a rejected prompt on the same account.
            "uncertain"
        } else if j["switchOnly"] == true {
            navigate = true;
            "done"
        } else {
            let goal = jobs::goals(&self.store.home)?;
            let latest = self.read_turn(thread)?;
            let fresh = jobs::from_turn(
                thread,
                &latest,
                goal.get(thread).unwrap_or(&V::Null),
                false,
                p["enabledAt"].as_i64().ok_or(UNKNOWN)?,
            );
            if fresh.as_ref() != Some(j) && !stopped_sleep(j, &latest, goal.get(thread)) {
                "skipped"
            } else {
                // After this commit, only an acknowledgement can advance the job.
                let record = &mut self.recovery.journal["pending"]["jobs"][i];
                record["phase"] = json!("sending");
                record["sentAt"] = json!(ms());
                self.persist()?;
                if j["goal"]["status"] == "usageLimited" {
                    self.resume_goal(&j["goal"], id)?
                }
                if let Err(e) = self.send_job(j, id) {
                    if e.code == "NOT_SENT" && j["goal"]["status"] != "usageLimited" {
                        self.recovery.journal["pending"]["jobs"][i] = j.clone();
                        self.persist()?;
                    }
                    return Err(e);
                }
                "sent"
            }
        };
        let record = &mut self.recovery.journal["pending"];
        record["jobs"][i]["phase"] = json!(next);
        if navigate {
            record["navigationAttempted"] = json!(true)
        }
        self.persist()?;
        if navigate {
            self.assert_active(id)?;
            let _ = self.navigate(thread, false);
        }
        Ok(())
    }
    pub fn recover_tick(&mut self) {
        if self.recovery.journal.is_null() || ms() < self.recovery.retry {
            return;
        }
        let manual = self.recovery.manual();
        let pending = !self.recovery.journal["pending"].is_null();
        let result = if self.recovery.counting() {
            self.countdown()
        } else if pending {
            self.resume()
        } else {
            self.watch()
        };
        if let Err(e) = result {
            if self.recovery.warning.is_some() {
                let _ = self.defer_countdown();
            }
            let waiting = e.code == "RECOVERY_WAIT" || e.message == BUSY;
            self.recovery.retry = ms()
                + if pending {
                    5000
                } else if self.quota_first_enabled() {
                    3000
                } else if waiting {
                    10000
                } else {
                    60000
                };
            let starting = self.recovery.journal["pending"]["stage"] == "switched"
                && (self.recovery.journal["pending"]["jobs"][0]["phase"] == "waiting"
                    || self.recovery.journal["pending"]["quotaFirst"] == true);
            let message = if waiting {
                &e.message
            } else if starting {
                "正在等待 Codex 确认新账号和额度，暂未发送续做指令。"
            } else {
                UNKNOWN
            };
            self.status("waiting", message)
        }
        if manual && self.recovery.status.is_object() {
            self.recovery.status["manual"] = json!(true);
        }
    }
}
fn same_goal(g: &V, other: Option<&V>) -> bool {
    g.is_null()
        || other.is_some_and(|v| {
            matches!(text(&v["status"]), "active" | "complete")
                && ["goalId", "objectiveHash", "createdAt", "tokenBudget"]
                    .iter()
                    .all(|k| g[*k] == v[*k])
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_selection_filters_ended_cancelled_old_and_handled_jobs() {
        let mk = |id: &str, status: &str, error: V, at: i64| {
            jobs::from_turn(
                "thread",
                &json!({"status":status,"id":id,"completedAt":at,"error":error}),
                &V::Null,
                true,
                9000,
            )
        };
        let limit = json!({"codexErrorInfo":"usageLimitExceeded"});
        let expired = json!({"codexErrorInfo":"unauthorized","message":"Your access token could not be refreshed because your refresh token was revoked."});
        let turns = [
            mk("cancelled", "interrupted", V::Null, 11),
            mk("old", "failed", limit.clone(), 8),
            mk("finished", "completed", V::Null, 11),
            mk("handled", "failed", limit.clone(), 12),
            mk(
                "unexpected",
                "failed",
                json!({"message":"network error"}),
                14,
            ),
            mk("quota", "failed", limit, 11),
            mk("login", "failed", expired, 12),
        ];
        let jobs = manual_jobs(
            turns.into_iter().flatten().collect(),
            &json!(["thread:handled"]),
        );
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0]["turnId"], "quota");
        assert_eq!(jobs[1]["authRevoked"], true);
        let pending = json!({"manual":true,"jobs":jobs});
        assert_eq!(
            fallback_jobs(&pending, &json!({"allowed":false})),
            Some(json!(jobs))
        );
        assert!(fallback_jobs(&pending, &json!({})).is_none());
    }

    #[test]
    fn countdown_uses_lowest_remaining_window_without_rounding_up() {
        let q = json!({"session":{"usedPercent":7},"weekly":{"usedPercent":40},
            "additional":[{"session":{"usedPercent":86.3}}]});
        assert_eq!(minimum_remaining(&q), Some(13));
        assert_eq!(minimum_remaining(&V::Null), None);
    }

    #[test]
    fn fallback_only_retries_waiting_jobs_and_never_loops() {
        let q = json!({"allowed":false});
        let jobs = json!([
            {"phase":"done"}, {"phase":"skipped"}, {"phase":"sent"}, {"phase":"sending"},
            {"phase":"uncertain"}, {"phase":"waiting","switchOnly":true},
            {"phase":"waiting","threadId":"t","turnId":"v"}
        ]);
        let first = pending_switch(&V::Null, "a", "b", &jobs, &json!(10), 20, true);
        assert!(fallback_jobs(&first, &V::Null).is_none());
        assert!(fallback_jobs(
            &first,
            &json!({"session":{"usedPercent":1,"resetsAt":ms()/1000+60}})
        )
        .is_none());
        assert!(
            fallback_jobs(&json!({"jobs":[{"phase":"waiting","switchOnly":true}]}), &q).is_none()
        );
        let remaining = fallback_jobs(&first, &q).unwrap();
        assert_eq!(remaining, json!([jobs[6]]));
        let next = pending_switch(&first, "b", "c", &remaining, &json!(10), 20, false);
        assert!(["a", "b", "c"].iter().all(|id| tried(&next, id)));
        assert!(!tried(&next, "d"));
        assert_eq!(next["usedReset"], true);
        assert_eq!(next["attention"], true);
    }

    #[test]
    fn journal_rejects_malformed_and_deduplicates() {
        assert!(parse(Some(r#"{"version":1,"handled":{},"excluded":{}}"#.into())).is_err());
        let mut j = parse(None).unwrap();
        let batch = json!([{"threadId":"t","turnId":"v"}]);
        remember(&mut j, &batch).unwrap();
        remember(&mut j, &batch).unwrap();
        assert_eq!(j["handled"], json!(["t:v"]));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod replay {
    use super::*;
    use crate::engine::Profile;
    use rusqlite::Connection;
    use std::{fs, sync::mpsc};

    fn fixture() -> (tempfile::TempDir, Core, String) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir(&home).unwrap();
        let profile = Profile {
            home: home.clone(),
            app_data: tmp.path().to_owned(),
            isolated: false,
            verify: false,
            vault: None,
        };
        let core = Core::new(None, profile, mpsc::channel().0, Default::default());
        fs::create_dir(&core.store.root).unwrap();
        let auth = crate::tests::auth("test");
        fs::write(home.join("auth.json"), &auth).unwrap();
        (tmp, core, auth)
    }

    #[test]
    fn only_live_verification_can_restore_an_old_low_balance() {
        let (_tmp, mut core, auth) = fixture();
        let live = Auth::parse(auth).unwrap();
        let limit =
            json!({"session":{"usedPercent":100,"resetsAt":ms()/1000+3600},"checkedAt": now()});
        core.store.index = json!({"accounts":[{"id":"live","identity":live.identity},
            {"id":"old","quotaSnapshot":limit},{"id":"other"}],
            "activeAccountId":"live","settings":{"autoSwitchOnLimit":true}});
        core.recovery.journal = parse(None).unwrap();
        let available = json!({"session":{"usedPercent":15,"resetsAt":ms()/1000+3600},"authFingerprint":"mock"});
        core.recovery.quotas = Some(json!({"old":available,"other":limit}));
        assert!(core.candidate("live").unwrap().is_none());
        core.store.index["accounts"][1]["quotaSnapshot"]["checkedAt"] = iso(ms() - 301000);
        core.recovery.quotas = Some(json!({"old":available,"other":available}));
        assert_eq!(core.candidate("live").unwrap().unwrap().id, "other");
        core.recovery.quotas = Some(json!({"old":available,"other":limit}));
        assert_eq!(core.candidate("live").unwrap().unwrap().remaining, Some(85));
        core.recovery.quotas = Some(json!({"old":{},"other":limit}));
        assert!(core.candidate("live").unwrap().is_none());
    }

    #[test]
    fn two_limits_wait_for_live_work_but_not_retired_account_copies() {
        let (_tmp, mut core, auth) = fixture();
        let home = core.store.home.clone();
        let enabled = ms() - 120000;
        let recent = ms() / 1000 - 30;
        let old = recent - 3600;
        let live = Auth::parse(auth.clone()).unwrap();
        core.store.index = json!({
            "accounts":[{"id":"active","identity":live.identity},{"id":"backup"}],
            "activeAccountId":"active","settings":{"autoSwitchOnLimit":true,"autoSwitchEnabledAt":enabled}
        });
        core.recovery.journal = parse(None).unwrap();
        core.recovery.quotas = Some(json!({"active":{"limitReached":true},
            "backup":{"session":{"usedPercent":2,"resetsAt":ms()/1000+300},"authFingerprint":"mock"}}));
        let state = Connection::open(home.join("state_1.sqlite")).unwrap();
        state.execute_batch("CREATE TABLE threads(id,archived,source,originator,history_mode,rollout_path,updated_at);").unwrap();
        let history = Connection::open(home.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch("CREATE TABLE thread_turns(thread_id,turn_id,status,completed_at,error_json,rollout_byte_offset,rollout_end_byte_offset,rollout_ordinal);
            CREATE TABLE thread_history_projection_state(thread_id,next_rollout_byte_offset);").unwrap();
        let queue = Connection::open(home.join("queue_1.sqlite")).unwrap();
        queue
            .execute_batch("CREATE TABLE queued_items(id);")
            .unwrap();
        let add = |logical: &str, physical: &str, updated, status: &str, len: i64| {
            let path = home.join(format!(
                "rollout-2026-12-11T10-00-00-{logical}_{physical}.jsonl"
            ));
            state
                .execute(
                    "INSERT INTO threads VALUES(?1,0,'vscode','Codex Desktop','paginated',?2,?3)",
                    rusqlite::params![logical, path.to_str(), updated],
                )
                .unwrap();
            history
                .execute(
                    "INSERT INTO thread_turns VALUES(?1,'turn',?2,?3,?4,0,?5,1)",
                    rusqlite::params![
                        physical,
                        status,
                        updated,
                        r#"{"codexErrorInfo":"usageLimitExceeded"}"#,
                        len
                    ],
                )
                .unwrap();
            history
                .execute(
                    "INSERT INTO thread_history_projection_state VALUES(?1,?2)",
                    rusqlite::params![physical, len],
                )
                .unwrap();
            path
        };
        let first = uuid();
        add(&first, &first, recent, "inProgress", 0);
        core.recover_tick();
        assert_eq!(core.recovery.status(true)["state"], "watching");
        let second = uuid();
        add(&second, &second, recent, "failed", 0);
        core.recover_tick();
        assert!(text(&core.recovery.status["message"]).contains("在运行"));
        assert!(!core.recovery.counting());
        history
            .execute(
                "UPDATE thread_turns SET status='failed' WHERE thread_id=?",
                [&first],
            )
            .unwrap();
        queue
            .execute_batch("INSERT INTO queued_items VALUES(1)")
            .unwrap();
        assert!(core.watch().unwrap_err().message.contains("排队"));
        queue.execute_batch("DELETE FROM queued_items").unwrap();

        let logical = uuid();
        let copy = uuid();
        let marker =
            json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn"}});
        let done = json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":logical,
            "turn_id":"turn","item":{"type":"CommandExecution","status":"completed"}}});
        let settings = json!({"type":"event_msg","payload":{"type":"thread_settings_applied"}});
        let log = format!("{marker}\n{done}\n{settings}\n");
        let path = add(&logical, &copy, old, "completed", log.len() as i64);
        fs::write(&path, &log).unwrap();
        let gone = uuid();
        add(&gone, &uuid(), old, "completed", 123);
        state
            .execute(
                "UPDATE threads SET updated_at=? WHERE id=?",
                rusqlite::params![recent, gone],
            )
            .unwrap();
        assert!(core.watch().unwrap_err().message.contains("同步"));
        state
            .execute(
                "UPDATE threads SET updated_at=? WHERE id=?",
                rusqlite::params![old, gone],
            )
            .unwrap();
        for changed in [
            log.replacen("task_complete", "other_message", 1),
            log.replace("item_completed", "item_started__"),
            log.replace("completed\"}", "running__\"}"),
            log.replace(&logical, &uuid()),
            log.replace("turn_id\":\"turn", "turn_id\":\"next"),
            format!("{log}extra"),
        ] {
            assert_ne!(log, changed);
            fs::write(&path, changed).unwrap();
            assert!(core.watch().unwrap_err().message.contains("同步"));
        }
        fs::write(path, log).unwrap();
        // An old guardian can have a fully projected context but no turn.
        let guard = uuid();
        let guard_path = home.join(format!("{guard}.jsonl"));
        let source = json!({"subagent":{"other":"guardian"}});
        let meta = json!({"type":"session_meta","payload":{"source":source,"id":guard}});
        let compact = json!({"type":"response_item","payload":{"type":"compaction"}});
        let applied = json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":guard}});
        let context = format!("{meta}\n{compact}\n{applied}\n");
        state
            .execute(
                "INSERT INTO threads VALUES(?1,0,?2,'Codex Desktop','paginated',?3,?4)",
                rusqlite::params![guard, source.to_string(), guard_path.to_str(), recent],
            )
            .unwrap();
        history
            .execute(
                "INSERT INTO thread_history_projection_state VALUES(?1,?2)",
                rusqlite::params![guard, context.len()],
            )
            .unwrap();
        fs::write(&guard_path, &context).unwrap();
        assert!(core.watch().unwrap_err().message.contains("同步"));
        state
            .execute(
                "UPDATE threads SET updated_at=? WHERE id=?",
                rusqlite::params![old, guard],
            )
            .unwrap();
        for invalid in [
            context.replace(&guard, &uuid()),
            context.replace("compaction", "tool_start"),
            format!("{context}{marker}\n"),
        ] {
            fs::write(&guard_path, invalid).unwrap();
            assert!(core.watch().unwrap_err().message.contains("同步"));
        }
        fs::write(&guard_path, context).unwrap();
        let sleeper = uuid();
        let timer = crate::history::waiting_log(&sleeper, ms() - 1000);
        let timer_path = add(&sleeper, &sleeper, old, "inProgress", timer.len() as i64);
        fs::write(&timer_path, &timer).unwrap();
        core.watch().unwrap();
        assert_eq!(core.ready_countdown().unwrap()["taskCount"], 3);
        let batch = core.recovery.warning.as_ref().unwrap().batch.clone();
        let job = &batch[2];
        assert_eq!(job["threadId"], sleeper);
        assert!(stopped_sleep(
            job,
            &json!({"id":"turn","status":"interrupted"}),
            None
        ));
        assert!(!stopped_sleep(
            job,
            &json!({"id":"new","status":"interrupted"}),
            None
        ));
        assert!(!stopped_sleep(
            job,
            &json!({"id":"turn","status":"completed"}),
            None
        ));
        assert!(core.validate_batch(&json!([batch[0], batch[1]])).is_err());
        fs::write(&timer_path, timer.replace("clock", "other")).unwrap();
        assert!(core.validate_batch(&batch).is_err());
        fs::write(&timer_path, timer).unwrap();
        core.validate_batch(&batch).unwrap();
        assert_eq!(core.cancel_countdown().unwrap(), true);
        core.watch().unwrap();
        assert!(!core.recovery.counting());
        assert_eq!(fs::read_to_string(home.join("auth.json")).unwrap(), auth);
    }

    #[test]
    fn depleted_backup_prompts_for_next_account_and_cancel_survives_reload() {
        let (_tmp, mut core, auth) = fixture();
        let home = core.store.home.clone();
        let live = Auth::parse(auth.clone()).unwrap();
        let thread = uuid();
        let enabled = ms() - 120000;
        let completed = ms() / 1000 - 30;
        core.store.index = json!({
            "accounts":[{"id":"a"},{"id":"b","identity":live.identity,"lastSwitchedAt":now()},
                {"id":"c","displayName":"Next"}],
            "activeAccountId":"b","settings":{"autoSwitchOnLimit":true,"autoSwitchEnabledAt":enabled}
        });
        let state = Connection::open(home.join("state_1.sqlite")).unwrap();
        state.execute_batch("CREATE TABLE threads(id,archived,source,originator,history_mode,rollout_path,updated_at);").unwrap();
        state
            .execute(
                "INSERT INTO threads VALUES(?1,0,'vscode','Codex Desktop','paginated',?2,?3)",
                rusqlite::params![thread, home.join("missing").to_str(), completed],
            )
            .unwrap();
        let history = Connection::open(home.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch("CREATE TABLE thread_turns(thread_id,turn_id,status,completed_at,error_json,rollout_byte_offset,rollout_end_byte_offset,rollout_ordinal);
            CREATE TABLE thread_history_projection_state(thread_id,next_rollout_byte_offset);").unwrap();
        history
            .execute(
                "INSERT INTO thread_turns VALUES(?1,'turn','failed',?2,?3,0,0,0)",
                rusqlite::params![
                    thread,
                    completed,
                    r#"{"codexErrorInfo":"usageLimitExceeded"}"#
                ],
            )
            .unwrap();
        history
            .execute(
                "INSERT INTO thread_history_projection_state VALUES(?1,0)",
                [&thread],
            )
            .unwrap();
        Connection::open(home.join("queue_1.sqlite"))
            .unwrap()
            .execute_batch("CREATE TABLE queued_items(id);")
            .unwrap();
        let batch = json!([{"threadId":thread,"turnId":"turn","phase":"waiting"}]);
        core.recovery.journal = parse(None).unwrap();
        let mut p = pending_switch(
            &V::Null,
            "a",
            "b",
            &batch,
            &json!(enabled),
            enabled + 1000,
            false,
        );
        p["stage"] = json!("switched");
        core.recovery.journal["pending"] = p;
        let available = json!({"session":{"usedPercent":2,"resetsAt":ms()/1000+300},"authFingerprint":"synthetic"});
        core.recovery.quotas = Some(json!({"a":available,"b":{},"c":available}));
        assert!(core.resume().is_err());
        assert!(!core.recovery.counting());
        core.recovery.quotas.as_mut().unwrap()["b"] = json!({"limitReached":true});
        core.store.index["accounts"][2]["needsReauth"] = json!(true);
        core.recover_tick();
        assert!(!core.recovery.counting());
        assert_eq!(core.recovery.status["state"], "waiting");
        assert!(core.recovery.retry > ms());
        core.store.index["accounts"][2]["needsReauth"] = json!(false);
        core.recovery.retry = 0;
        core.recover_tick();
        let warning = core.recovery.warning.as_ref().unwrap();
        assert_eq!(warning.target.as_ref().unwrap().id, "c");
        assert_eq!(warning.details["remainingPercent"], 98);
        assert_eq!(warning.batch, batch);
        core.recovery.quotas.as_mut().unwrap()["b"] = available;
        assert!(core.confirm_source("b", &batch, false).is_err());
        assert_eq!(core.ready_countdown().unwrap()["taskCount"], 1);
        assert!(
            core.recovery.journal["excluded"]["b"]["retryAt"]
                .as_i64()
                .unwrap()
                > ms()
        );
        assert_eq!(core.cancel_countdown().unwrap(), true);
        core.recovery = Recovery::default();
        core.load_recovery().unwrap();
        assert!(core.recovery.journal["pending"].is_null());
        assert_eq!(fs::read_to_string(home.join("auth.json")).unwrap(), auth);
    }

    #[test]
    fn interrupted_switch_and_unacknowledged_send_are_never_replayed() {
        let (_tmp, mut core, auth) = fixture();
        let home = core.store.home.clone();
        let live = Auth::parse(auth.clone()).unwrap();
        let enabled = ms() - 120000;
        core.store.index = json!({"accounts":[{"id":"dest","identity":live.identity}],"activeAccountId":"dest","settings":{"autoSwitchOnLimit":true,"autoSwitchEnabledAt":enabled}});
        let pending = json!({"stage":"switching","targetId":"dest","enabledAt":enabled,"createdAt":ms(),"jobs":[{"threadId":"t","turnId":"turn","phase":"sending","sentAt":ms()-61000}]});
        core.recovery.journal =
            json!({"version":2,"handled":["t:turn"],"pending":pending,"excluded":{}});
        core.persist().unwrap();
        core.resume().unwrap();
        assert!(core.recovery.journal["pending"].is_null());
        assert_eq!(core.recovery.status["state"], "attention");
        for (name,sql) in [
            ("state","CREATE TABLE threads(id,archived,source,originator,history_mode,rollout_path); INSERT INTO threads VALUES('t',0,'vscode','Codex Desktop','paginated','test');"),
            ("thread_history","CREATE TABLE thread_turns(thread_id,turn_id,status,completed_at,error_json,rollout_byte_offset,rollout_end_byte_offset,rollout_ordinal); INSERT INTO thread_turns VALUES('t','turn','failed',1,NULL,0,0,0);"),
            ("queue","CREATE TABLE queued_items(id);"),
        ]{Connection::open(home.join(format!("{name}_1.sqlite"))).unwrap().execute_batch(sql).unwrap();}
        core.recovery.journal["pending"] = pending;
        core.recovery.journal["pending"]["stage"] = json!("switched");
        core.persist().unwrap();
        core.recovery = Recovery::default();
        core.load_recovery().unwrap();
        core.resume().unwrap();
        assert_eq!(
            core.recovery.journal["pending"]["jobs"][0]["phase"],
            "uncertain"
        );
        core.resume().unwrap();
        assert_eq!(core.recovery.status["state"], "attention");
        assert_eq!(fs::read_to_string(home.join("auth.json")).unwrap(), auth);
        core.recovery.warning = Some(Warning {
            source: "dest".into(),
            target: Some(Candidate {
                id: "alt".into(),
                fingerprint: "synthetic".into(),
                remaining: None,
                credit: V::Null,
            }),
            batch: json!([{"threadId":"t","turnId":"second"}]),
            details: json!({"seconds":10}),
            deadline: None,
            last: ms(),
        });
        assert_eq!(core.ready_countdown().unwrap()["seconds"], 10);
        assert_eq!(core.cancel_countdown().unwrap(), true);
        assert_eq!(core.cancel_countdown().unwrap(), false);
        core.load_recovery().unwrap();
        assert_eq!(
            core.recovery.journal["handled"],
            json!(["t:turn", "t:second"])
        );
    }
}

#[cfg(all(test, windows))]
mod manual_replay {
    mod background;
    mod quick;
    mod recent;
    use super::*;
    use crate::{engine::Profile, tests::auth, windows_bridge::SimulatedDesktop};
    use std::{fs, sync::mpsc};

    // The simulated desktop replaces process control, dialogs and pipe I/O.
    // The account store, transactions, SQLite reads and scheduler are real.
    fn fixture() -> (tempfile::TempDir, Core, String) {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile {
            app_data: tmp.path().join("app"),
            home: tmp.path().join("home"),
            isolated: false,
            verify: false,
            vault: None,
        };
        let mut core = Core::new(None, profile, mpsc::channel().0, Default::default());
        let desktop = SimulatedDesktop::default();
        desktop.running.set(true);
        *desktop.recent.borrow_mut() =
            json!({"threads":[{"id":"demo","kind":"codex","hostId":"local","status":"idle"}]});
        *desktop.history.borrow_mut() = json!({"threads":[]});
        *desktop.turn.borrow_mut() = json!({"id":"failed-turn","status":"failed","completedAt":ms()/1000,
            "error":{"codexErrorInfo":"usageLimitExceeded"}});
        core.recovery.desktop = Some(desktop);
        fs::create_dir(&core.store.home).unwrap();
        core.store.open().unwrap();
        core.load_recovery().unwrap();
        for name in ["standby", "origin"] {
            fs::write(core.store.home.join("auth.json"), auth(name)).unwrap();
            core.store.sync(Some(name)).unwrap();
        }
        core.store
            .edit(|idx| {
                idx["accounts"][1]["lastSwitchedAt"] = iso(ms() - 120000);
                Ok(())
            })
            .unwrap();
        let target = text(&core.store.rows()[0]["id"]).to_owned();
        let db = rusqlite::Connection::open(core.store.home.join("state_1.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id,archived,updated_at);")
            .unwrap();
        db.execute("INSERT INTO threads VALUES('demo',0,?1)", [ms() / 1000])
            .unwrap();
        core.recovery.quotas =
            Some(json!({(target.clone()):{"session":{"usedPercent":5,"resetsAt":ms()/1000+300}}}));
        (tmp, core, target)
    }
    #[test]
    fn manual_resume_is_one_shot_without_enabling_automatic_switches() {
        let (_tmp, mut core, target) = fixture();
        assert_eq!(core.store.setting("autoSwitchOnLimit"), false);
        assert!(!core.switch_and_resume(&target).unwrap());
        assert_eq!(core.store.current().unwrap().raw, auth("origin"));
        core.recovery
            .desktop
            .as_ref()
            .unwrap()
            .confirmations
            .set(true);
        assert!(core.switch_and_resume(&target).unwrap());
        assert_eq!(core.store.current().unwrap().raw, auth("standby"));
        assert!(core.recovery.manual());
        core.recover_tick();
        core.recover_tick();
        let desktop = core.recovery.desktop.as_ref().unwrap();
        assert_eq!(desktop.sent.borrow().len(), 1);
        assert_eq!(desktop.sent.borrow()[0]["threadId"], "demo");
        *desktop.turn.borrow_mut() = json!({"id":"next","status":"completed"});
        core.recover_tick();
        core.recover_tick();
        assert!(!core.recovery.manual());
        assert_eq!(core.recovery.status(false)["state"], "resumed");
        assert_eq!(core.store.setting("autoSwitchOnLimit"), false);
    }

    #[test]
    fn changed_turn_or_restart_prevents_a_manual_send() {
        for restart in [false, true] {
            let (_tmp, mut core, target) = fixture();
            core.recovery
                .desktop
                .as_ref()
                .unwrap()
                .confirmations
                .set(true);
            core.switch_and_resume(&target).unwrap();
            if restart {
                core.load_recovery().unwrap();
            } else {
                *core.recovery.desktop.as_ref().unwrap().turn.borrow_mut() =
                    json!({"id":"different","status":"completed"});
                core.recover_tick();
                core.recover_tick();
            }
            assert!(!core.recovery.manual());
            assert!(core
                .recovery
                .desktop
                .as_ref()
                .unwrap()
                .sent
                .borrow()
                .is_empty());
        }
    }

    fn add_backup(core: &mut Core, label: &str, reset_in: i64) -> String {
        let raw = auth(label);
        let saved = Auth::parse(raw.clone()).unwrap();
        core.store
            .save_batch(vec![(saved, label.into(), true, false)], false)
            .unwrap();
        let id = text(&core.store.rows().last().unwrap()["id"]).to_owned();
        let q = json!({"session":{"usedPercent":4,"resetsAt":ms()/1000+reset_in},"authFingerprint":hash(&raw)});
        core.store
            .edit(|idx| {
                idx["accounts"].as_array_mut().unwrap().last_mut().unwrap()["quotaSnapshot"] =
                    q.clone();
                Ok(())
            })
            .unwrap();
        core.recovery.quotas.as_mut().unwrap()[&id] = q;
        id
    }

    fn begin_manual(core: &mut Core, target: &str) {
        core.recovery
            .desktop
            .as_ref()
            .unwrap()
            .confirmations
            .set(true);
        assert!(core.switch_and_resume(target).unwrap());
        core.recovery.quotas.as_mut().unwrap()[target] = json!({"allowed":false});
    }

    fn expire(core: &mut Core, target: &str) {
        let warning = core.recovery.warning.as_ref().expect("countdown");
        assert_eq!(warning.target.as_ref().unwrap().id, target);
        let details = core.ready_countdown().unwrap();
        assert_eq!(details["taskCount"], 1);
        assert_eq!(details["usesReset"], false);
        assert_eq!(details["manual"], core.recovery.manual());
        core.recovery.warning.as_mut().unwrap().deadline = Some(Instant::now());
        core.recover_tick();
    }

    #[test]
    fn manual_follows_multiple_empty_accounts_and_sends_once() {
        let (_tmp, mut core, target) = fixture();
        let original = text(&core.store.index["activeAccountId"]).to_owned();
        let third = add_backup(&mut core, "third", 300);
        let fourth = add_backup(&mut core, "fourth", 600);
        let online = core.recovery.quotas.as_ref().unwrap()[&third].clone();
        core.recovery.quotas.as_mut().unwrap()[&original] = online.clone();
        begin_manual(&mut core, &target);
        let cutoff = core.cutoff().unwrap();
        core.recover_tick();
        assert_eq!(
            core.recovery.warning.as_ref().unwrap().details["fallback"],
            true
        );
        expire(&mut core, &third);
        assert_eq!(core.store.current().unwrap().raw, auth("third"));
        assert!(core.recovery.manual());
        assert_eq!(core.cutoff().unwrap(), cutoff);
        assert_eq!(core.recovery.journal["pending"]["enabledAt"], cutoff);
        // The standby API was optimistic. The active desktop sees an empty pool.
        core.recovery.quotas.as_mut().unwrap()[&third] =
            json!({"additional":[{"limitReached":true}]});
        core.recover_tick();
        expire(&mut core, &fourth);
        assert_eq!(core.store.current().unwrap().raw, auth("fourth"));
        assert!(core.recovery.manual());
        let pending = &core.recovery.journal["pending"];
        assert!([&original, &target, &third, &fourth]
            .iter()
            .all(|id| tried(pending, id)));
        assert_eq!(pending["usedReset"], false);
        assert!(core
            .recovery
            .desktop
            .as_ref()
            .unwrap()
            .sent
            .borrow()
            .is_empty());
        core.recover_tick();
        core.recover_tick();
        assert_eq!(
            core.recovery.desktop.as_ref().unwrap().sent.borrow().len(),
            1
        );
        *core.recovery.desktop.as_ref().unwrap().turn.borrow_mut() =
            json!({"id":"continued","status":"completed"});
        core.recover_tick();
        core.recover_tick();
        assert_eq!(core.recovery.status(false)["state"], "resumed");
        assert!(!core.recovery.manual());
        assert_eq!(core.store.setting("autoSwitchOnLimit"), false);
        assert_eq!(
            core.recovery.journal["handled"],
            json!(["demo:failed-turn"])
        );
    }

    #[test]
    fn failed_preflight_skips_empty_candidate_without_restarting_codex() {
        let (_tmp, mut core, target) = fixture();
        let third = add_backup(&mut core, "third", 300);
        let fourth = add_backup(&mut core, "fourth", 600);
        begin_manual(&mut core, &target);
        core.recover_tick();
        core.recovery.quotas.as_mut().unwrap()[&third]["allowed"] = json!(false);
        // Simulate a configured 3 minute countdown.
        core.recovery.journal["pending"]["createdAt"] = json!(ms() - 180_000);
        expire(&mut core, &third);
        assert_eq!(core.store.current().unwrap().raw, auth("standby"));
        assert!(!core.recovery.counting());
        assert!(core.recovery.journal["excluded"][&third].is_object());
        core.recover_tick();
        expire(&mut core, &fourth);
        core.recover_tick();
        assert_eq!(core.store.current().unwrap().raw, auth("fourth"));
        assert_eq!(
            core.recovery.desktop.as_ref().unwrap().sent.borrow().len(),
            1
        );
    }

    fn rejected_prompt(core: &mut Core, target: &str) {
        core.recovery
            .desktop
            .as_ref()
            .unwrap()
            .confirmations
            .set(true);
        assert!(core.switch_and_resume(target).unwrap());
        core.recover_tick();
        let desktop = core.recovery.desktop.as_ref().unwrap();
        let prompt = desktop.sent.borrow()[0]["prompt"].clone();
        *desktop.turn.borrow_mut() = json!({
            "id":"rejected","status":"failed","completedAt":ms()/1000,
            "error":{"codexErrorInfo":"usageLimitExceeded"},
            "items":[{"type":"userMessage","content":[{"type":"text","text":prompt}]}]
        });
        core.recovery.quotas.as_mut().unwrap()[target] = json!({"allowed":false});
    }

    #[test]
    fn confirmed_quota_rejection_after_send_moves_to_another_account() {
        let (_tmp, mut core, target) = fixture();
        let third = add_backup(&mut core, "third", 300);
        rejected_prompt(&mut core, &target);
        core.recover_tick();
        assert_eq!(
            core.recovery.journal["pending"]["rejectedTurn"],
            "demo:rejected"
        );
        core.recover_tick();
        expire(&mut core, &third);
        assert_eq!(core.store.current().unwrap().raw, auth("third"));
        core.recover_tick();
        let desktop = core.recovery.desktop.as_ref().unwrap();
        assert_eq!(desktop.sent.borrow().len(), 2);
        *desktop.turn.borrow_mut() = json!({"id":"continued","status":"completed"});
        core.recover_tick();
        core.recover_tick();
        assert_eq!(core.recovery.status(false)["state"], "resumed");
        assert_eq!(
            core.recovery.journal["handled"],
            json!(["demo:failed-turn", "demo:rejected"])
        );
    }

    #[test]
    fn ambiguous_or_unrelated_failures_never_resend_or_report_success() {
        for event in [
            "different",
            "unconfirmed",
            "missing",
            "old",
            "network",
            "interrupted",
            "quota-recovered",
        ] {
            let (_tmp, mut core, target) = fixture();
            add_backup(&mut core, "third", 300);
            rejected_prompt(&mut core, &target);
            {
                let mut turn = core.recovery.desktop.as_ref().unwrap().turn.borrow_mut();
                match event {
                    "different" => turn["items"][0]["content"][0]["text"] = json!("my own task"),
                    "unconfirmed" => {
                        core.recovery.journal["pending"]["jobs"][0]["phase"] = json!("sending")
                    }
                    "missing" => turn["items"] = V::Null,
                    "old" => turn["completedAt"] = json!(ms() / 1000 - 100),
                    "network" => turn["error"]["codexErrorInfo"] = json!("network"),
                    "interrupted" => turn["status"] = json!("interrupted"),
                    _ => {}
                }
            }
            core.recover_tick();
            if event == "quota-recovered" {
                core.recovery.quotas.as_mut().unwrap()[&target] =
                    json!({"session":{"usedPercent":3,"resetsAt":ms()/1000+600}});
            }
            core.recover_tick();
            if core.recovery.manual() {
                core.recover_tick();
            }
            assert_eq!(core.recovery.status(false)["state"], "attention", "{event}");
            assert!(!core.recovery.counting());
            assert_eq!(core.store.current().unwrap().raw, auth("standby"));
            assert_eq!(
                core.recovery.desktop.as_ref().unwrap().sent.borrow().len(),
                1
            );
        }
    }

    #[test]
    fn exhausted_or_unverified_backups_do_not_loop_or_use_reset_cards() {
        let (_tmp, mut core, target) = fixture();
        let third = add_backup(&mut core, "third", 300);
        let fourth = add_backup(&mut core, "fourth", 600);
        core.store
            .edit(|idx| {
                idx["settings"]["autoResetOnWeeklyLimit"] = json!(true);
                idx["accounts"][3]["needsReauth"] = json!(true);
                Ok(())
            })
            .unwrap();
        core.recovery.quotas.as_mut().unwrap()[&third] =
            json!({"allowed":false, "resetCredits":{"availableCount":1}});
        begin_manual(&mut core, &target);
        // Unknown active usage must never be interpreted as a quota failure.
        core.recovery.quotas.as_mut().unwrap()[&target] = json!({});
        core.recover_tick();
        assert_eq!(core.recovery.status(false)["state"], "waiting");
        assert!(core.recovery.manual() && !core.recovery.counting());
        core.recovery.quotas.as_mut().unwrap()[&target] = json!({"limitReached":true});
        core.recovery.retry = 0;
        core.recover_tick();
        assert_eq!(core.recovery.status(false)["message"], NO_BACKUP);
        assert!(!core.recovery.manual() && !core.recovery.counting());
        assert!(core.recovery.journal["pending"].is_null());
        assert!(core
            .store
            .rows()
            .iter()
            .all(|r| r["autoResetAttempt"].is_null()));
        assert_eq!(core.store.current().unwrap().raw, auth("standby"));
        assert_ne!(core.store.index["activeAccountId"], fourth);
        assert!(core
            .recovery
            .desktop
            .as_ref()
            .unwrap()
            .sent
            .borrow()
            .is_empty());
    }

    #[test]
    fn fallback_cancel_restart_and_changed_thread_block_further_switches() {
        for event in ["cancel", "reload", "changed", "recovered"] {
            let (_tmp, mut core, target) = fixture();
            let third = add_backup(&mut core, "third", 300);
            begin_manual(&mut core, &target);
            core.recover_tick();
            assert!(core.recovery.counting());
            match event {
                "cancel" => {
                    assert_eq!(core.cancel_countdown().unwrap(), true);
                }
                "reload" => {
                    core.load_recovery().unwrap();
                }
                "changed" => {
                    *core.recovery.desktop.as_ref().unwrap().turn.borrow_mut() =
                        json!({"id":"changed","status":"completed"});
                    expire(&mut core, &third);
                }
                _ => {
                    core.recovery.quotas.as_mut().unwrap()[&target] =
                        json!({"session":{"usedPercent":3,"resetsAt":ms()/1000+600}});
                    expire(&mut core, &third);
                }
            }
            assert!(!core.recovery.counting());
            assert_eq!(core.store.current().unwrap().raw, auth("standby"));
            assert!(core
                .recovery
                .desktop
                .as_ref()
                .unwrap()
                .sent
                .borrow()
                .is_empty());
            core.load_recovery().unwrap();
            assert!(core.recovery.journal["pending"].is_null());
            assert_eq!(
                core.recovery.journal["handled"],
                json!(["demo:failed-turn"])
            );
        }
    }

    #[test]
    fn global_auto_switch_also_rechecks_the_new_account_before_resuming() {
        let (_tmp, mut core, target) = fixture();
        let source = text(&core.store.index["activeAccountId"]).to_owned();
        let third = add_backup(&mut core, "third", 600);
        core.store
            .edit(|idx| {
                idx["settings"]["autoSwitchOnLimit"] = json!(true);
                idx["settings"]["autoSwitchEnabledAt"] = json!(ms() - 90000);
                idx["accounts"][0]["quotaSnapshot"] =
                    json!({"session":{"usedPercent":3,"resetsAt":ms()/1000+90}});
                Ok(())
            })
            .unwrap();
        core.recovery.quotas.as_mut().unwrap()[&source] = json!({"limitReached":true});
        core.recovery.quotas.as_mut().unwrap()[&target]["authFingerprint"] =
            json!(hash(&auth("standby")));
        core.recover_tick();
        expire(&mut core, &target);
        assert_eq!(core.store.current().unwrap().raw, auth("standby"));
        core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
        core.recover_tick();
        expire(&mut core, &third);
        assert_eq!(core.store.current().unwrap().raw, auth("third"));
        assert!(!core.recovery.manual());
        core.recover_tick();
        core.recover_tick();
        assert_eq!(
            core.recovery.desktop.as_ref().unwrap().sent.borrow().len(),
            1
        );
        assert_eq!(core.store.setting("autoSwitchOnLimit"), true);
    }
}
