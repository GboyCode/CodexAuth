//! On Windows the current desktop can report its own ordinary quota before
//! a turn fails. This optional path never waits for the rest of the history.
//! Only after switching do we look for one eligible interrupted turn.
use super::*;

const NO_STANDBY: &str = "未找到有额度的备用账号。保留当前登录，1 分钟后重新检查。";
const NO_JOB: &str = "账号已切换，没有符合续做条件的中断任务。";

// This is a live desktop response for the active workspace. The conservative
// 98% standby threshold and additional model pools must not trigger a restart.
fn ordinary(q: &V) -> Option<bool> {
    if let Some(allowed) = q["allowed"].as_bool() {
        return Some(allowed);
    }
    if q["limitReached"] == true {
        return Some(false);
    }
    if q["unknownWindow"] == true {
        return None;
    }
    let mut available = None;
    for w in [&q["session"], &q["weekly"]]
        .into_iter()
        .filter(|w| !w.is_null())
    {
        let used = w["usedPercent"].as_f64()?;
        if !(0.0..=100.).contains(&used) || w["resetsAt"].as_f64()? * 1000. <= ms() as f64 {
            return None;
        }
        if used == 100. {
            return Some(false);
        }
        available = Some(true);
    }
    available
}

pub(super) fn resume_available(pending: &V, q: &V) -> Option<bool> {
    if pending["quotaFirst"] == true {
        ordinary(q)
    } else {
        quota::available(q)
    }
}

impl Core {
    pub(crate) fn quota_first_enabled(&self) -> bool {
        cfg!(windows)
            && self.store.setting("autoSwitchOnLimit") == true
            && self.store.setting("switchOnExhaustion") == true
            && !self.recovery.manual()
    }

    pub(super) fn countdown_seconds(&self, spend: bool) -> u64 {
        let seconds = self
            .store
            .setting("autoSwitchCountdownSeconds")
            .as_u64()
            .filter(|s| *s <= 300)
            .unwrap_or(5);
        if spend && seconds == 0 {
            5
        } else {
            seconds
        }
    }

    pub(super) fn limit_key(&self, id: &str) -> Result<V> {
        let row = &self.store.rows()[self.store.pos(id)?];
        Ok(json!(hash(
            &json!([
                id,
                row["lastSwitchedAt"],
                self.store.setting("autoSwitchEnabledAt")
            ])
            .to_string()
        )))
    }

    fn live_limits(&mut self, source: &str) -> Result<V> {
        self.assert_active(source)?;
        #[cfg(test)]
        if self.recovery.quotas.is_some() {
            return self.recovery_quota(source);
        }
        // A saved token may have expired even while the live desktop still
        // has a valid login. Never infer exhaustion from that or the cache.
        let workspace =
            text(&self.store.rows()[self.store.pos(source)?]["identity"]["userId"]).to_owned();
        if workspace.is_empty() {
            return Err(UNKNOWN.into());
        }
        let q = self.desktop_quota(&workspace)?;
        self.assert_active(source)?;
        Ok(q)
    }

    pub(super) fn resume_limits(&mut self, id: &str, pending: &V) -> Result<V> {
        if pending["quotaFirst"] == true {
            self.live_limits(id)
        } else {
            self.recovery_quota(id)
        }
    }

    pub(super) fn watch_quota(&mut self, source: &str) -> Result<bool> {
        let Ok(q) = self.live_limits(source) else {
            // An explicit sign-in failure can still use the protected route.
            return Ok(false);
        };
        match ordinary(&q) {
            Some(false) => {
                if self.recovery.journal["dismissedLimit"] != self.limit_key(source)? {
                    self.begin_quota_switch(source, json!([]))?;
                }
                Ok(true)
            }
            Some(true) => {
                self.recovery.waiting_for_standby = None;
                if !self.recovery.journal["dismissedLimit"].is_null() {
                    self.recovery.journal["dismissedLimit"] = V::Null;
                    self.persist()?;
                }
                Ok(false)
            }
            None => Ok(false),
        }
    }

    fn wait_for_standby(&mut self, source: &str) -> Result<()> {
        self.assert_active(source)?;
        self.recovery.waiting_for_standby = Some(source.to_owned());
        self.recovery.retry = ms() + 60_000;
        self.status("waiting", NO_STANDBY);
        Ok(())
    }

    pub(super) fn begin_quota_switch(&mut self, source: &str, batch: V) -> Result<()> {
        self.assert_active(source)?;
        if self.gravity_auto.counting() || !self.quota_first_enabled() {
            return Ok(());
        }
        // Keep a persistent external CLI conflict quiet after the first
        // preflight. Once it clears, give the user a fresh cancellation window.
        #[cfg(windows)]
        if self.recovery.status["state"] == "waiting" {
            self.check_recovery_restart()?;
        }
        let seconds = self.countdown_seconds(false);
        // Show the first countdown immediately. On later retries avoid a
        // recurring popup while all standby accounts are still exhausted.
        if seconds > 0
            && self.recovery.waiting_for_standby.as_deref() == Some(source)
            && self.candidate(source)?.is_none()
        {
            return self.wait_for_standby(source);
        }
        self.recovery.waiting_for_standby = None;
        let warning = Warning {
            source: source.to_owned(),
            target: None,
            batch,
            details: json!({"provider":"codex","quotaFirst":true,"seconds":seconds,
                "fallback":!self.recovery.journal["pending"].is_null(),"manual":false}),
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
            "已确认额度耗尽，即将重启 Codex 换号。可在倒计时窗口取消。",
        );
        Ok(())
    }

    pub(super) fn finish_quota_switch(&mut self, source: &str, batch: V) -> Result<()> {
        self.assert_active(source)?;
        if !self.quota_first_enabled() {
            return Err(UNKNOWN.into());
        }
        #[cfg(windows)]
        self.check_recovery_restart()?;
        self.status("checking", CHECK_NEXT);
        let Some(target) = self.candidate(source)? else {
            return self.wait_for_standby(source);
        };
        let q = self.live_limits(source)?;
        if ordinary(&q) != Some(false) {
            self.status("watching", "未确认当前账号仍然耗尽，已停止换号。");
            return Ok(());
        }
        if hash(&self.store.saved(&target.id)?.raw) != target.fingerprint {
            return self.defer_candidate(&target.id, UNVERIFIED);
        }
        self.commit_recovery(source, &target.id, &batch, retry_at(&q), false, true)
    }

    pub(super) fn after_quota_switch(&mut self, p: &V) -> Result<()> {
        if !self.quota_first_enabled() {
            return self.invalidate();
        }
        let id = text(&p["targetId"]);
        match ordinary(&self.live_limits(id)?) {
            Some(false) => return self.begin_quota_switch(id, json!([])),
            None => return Err(UNKNOWN.into()),
            Some(true) => {}
        }
        #[cfg(windows)]
        {
            let cutoff = p["cutoff"].as_i64().ok_or(UNKNOWN)?;
            let until = p["closedAt"].as_i64().ok_or(UNKNOWN)?;
            let jobs = self.scan_jobs(cutoff, jobs::Scan::ClosedAt(until))?;
            self.assert_active(id)?;
            if let Some(job) = manual_jobs(jobs, &self.recovery.journal["handled"])
                .into_iter()
                .next()
            {
                let batch = json!([job]);
                let mut next = self.recovery.journal.clone();
                remember(&mut next, &batch)?;
                next["pending"]["jobs"] = batch;
                self.store.writable()?;
                atomic(&self.store.root.join(PATH), &next.to_string())?;
                self.recovery.journal = next;
                return Ok(());
            }
            // Allow a freshly launched desktop to populate Recent.
            if ms().saturating_sub(p["createdAt"].as_i64().unwrap_or_default()) < 9_000 {
                return Ok(());
            }
        }
        self.invalidate()?;
        self.status("switched", NO_JOB);
        Ok(())
    }
}
