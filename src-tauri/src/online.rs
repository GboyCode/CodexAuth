use crate::{
    auth::*,
    engine::Core,
    quota,
    services::{http, QUOTA, RESET, SUB, TOKEN},
    store::{atomic, read},
    Fail, Result,
};
use serde_json::{json, Value as V};

#[derive(Clone, Copy, PartialEq)]
pub enum Query {
    Manual,
    Scheduled,
    DesktopPoll,
    Recovery,
    KeepAlive,
}

type DesktopReader = fn(&mut Core, &str) -> Result<V>;

pub fn headers(a: &Auth) -> V {
    json!({"Authorization":format!("Bearer {}",text(&a.parsed["tokens"]["access_token"])),"ChatGPT-Account-Id":a.identity["userId"],"Accept":"application/json"})
}
pub fn body(v: &V) -> Result<V> {
    Ok(serde_json::from_str(text(&v["text"]))?)
}
pub fn due(a: &Auth) -> bool {
    a.expires > 0 && a.expires <= ms() + 300000
        || time(&a.parsed["last_refresh"]) <= ms() - 604800000
}
fn revoked(v: &V, token: bool) -> bool {
    let data = body(v).unwrap_or_default();
    let code = [
        &data["error"],
        &data["error"]["code"],
        &data["detail"],
        &data["detail"]["code"],
    ]
    .into_iter()
    .find_map(V::as_str)
    .unwrap_or_default();
    if token {
        matches!(v["status"].as_i64(), Some(400 | 401 | 403))
            && matches!(
                code,
                "invalid_grant"
                    | "refresh_token_expired"
                    | "refresh_token_reused"
                    | "refresh_token_invalidated"
                    | "token_revoked"
            )
    } else {
        v["status"] == 401 && code == "token_revoked"
    }
}
fn retry(v: &V) -> i64 {
    let s = text(&v["headers"]["retry-after"]);
    s.parse::<i64>()
        .ok()
        .map(|x| x.saturating_mul(1000))
        .or_else(|| {
            chrono::DateTime::parse_from_rfc2822(s)
                .ok()
                .map(|d| d.timestamp_millis() - ms())
        })
        .unwrap_or(0)
        .clamp(60000, 86400000)
}
impl Core {
    pub fn context(&mut self, id: &str) -> Result<(Auth, bool)> {
        if self.store.profile.isolated {
            return Err("隔离环境禁止联网。".into());
        }
        let i = self.store.pos(id)?;
        let k = key(&self.store.rows()[i]["identity"]);
        if let Some(raw) = read(&self.store.home.join("auth.json"))? {
            let live = Auth::parse(raw)?;
            if live.key() == k {
                return Ok((live, true));
            }
        }
        if self.store.index["activeAccountId"] == id {
            return Err("当前登录已改变，请先同步。".into());
        }
        let a = self.store.saved(id)?;
        if text(&a.identity["userId"]).is_empty() {
            return Err("无法确定工作区。".into());
        }
        Ok((a, false))
    }
    pub fn flush(&mut self) -> Result<()> {
        let Some((id, old, next)) = &self.pending else {
            return Ok(());
        };
        self.store.writable()?;
        let stored = if self.store.pos(id).is_ok() && self.store.blob(id).try_exists()? {
            Some(self.store.saved(id)?)
        } else {
            None
        };
        // A deleted or independently refreshed row must never be recreated or
        // overwritten. Preserve a rotated token before clearing the retry slot.
        let Some(stored) = stored.filter(|s| &s.raw == old || s.raw == next.raw) else {
            self.store.backup("refresh-conflict", &next.raw)?;
            self.pending = None;
            return Err("续期期间凭据已变化，已停止写入。".into());
        };
        let i = self.store.pos(id)?;
        if stored.raw != next.raw {
            let cipher = self.store.seal(&next.raw)?;
            atomic(&self.store.blob(id), &cipher)?;
        }
        self.store.edit(|idx| {
            next.mark(&mut idx["accounts"][i], true);
            Ok(())
        })?;
        self.pending = None;
        Ok(())
    }
    fn failed(&mut self, id: &str, status: &V, reauth: bool, uncertain: bool) -> Fail {
        let (code, msg) = if reauth {
            ("reauth", "官方已吊销此登录凭证，请在 Codex 中重新登录。")
        } else if uncertain {
            ("timeout", "续期结果不确定，稍后再试。")
        } else if status["status"] == 401 && self.store.index["activeAccountId"] == id {
            ("http", "当前登录未通过验证，请打开 Codex 更新登录后重试。")
        } else if status["network"] == "NETWORK_TIMEOUT" {
            ("timeout", "连接官方接口超时，请检查网络或代理设置。")
        } else if status["status"].is_null() {
            ("network", "无法连接官方接口，请检查网络或代理设置。")
        } else {
            ("http", "官方额度接口暂不可用，请稍后重试。")
        };
        let mut until = ms() + retry(status);
        if uncertain {
            until = until.max(ms() + 300000)
        }
        if status["status"] == 429 {
            self.schedule.backoff = until.max(ms() + 1800000);
            until = self.schedule.backoff
        }
        if let Ok(i) = self.store.pos(id) {
            let _ = self.store.edit(|idx| {
                let r = &mut idx["accounts"][i];
                let mut failure = json!({"source":"online-account","checkedAt":now(),"error":msg,
                    "code":code,"httpStatus":status["status"],"retryAt":until});
                failure["lastFailure"] = failure.clone();
                r["onlineQuotaStatus"] = failure;
                if reauth {
                    r["needsReauth"] = json!(true);
                    r["reauthMarkedAt"] = now();
                    r["reauthReason"] = json!(msg);
                }
                Ok(())
            });
        }
        Fail::from(msg)
    }
    fn renew(&mut self, id: &str, a: &Auth) -> Result<Auth> {
        let (fresh, active) = self.context(id)?;
        if active || fresh.raw != a.raw {
            return Err("账号状态已改变。".into());
        }
        let form = tauri::Url::parse("https://localhost/")
            .unwrap()
            .query_pairs_mut()
            .append_pair("client_id", "app_EMoamEEZ73f0CkXaXp7hrann")
            .append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", text(&a.parsed["tokens"]["refresh_token"]))
            .finish()
            .query()
            .unwrap_or_default()
            .to_string();
        // Never replay a token POST on network or disk failure.
        let res=http(&json!([TOKEN,"POST",{"Content-Type":"application/x-www-form-urlencoded","Accept":"application/json"},form])).map_err(|_|self.failed(id,&V::Null,false,true))?;
        if res["status"] != 200 {
            return Err(self.failed(id, &res, revoked(&res, true), true));
        }
        let tokens = body(&res).map_err(|_| self.failed(id, &res, false, true))?;
        if text(&tokens["access_token"]).is_empty() {
            return Err(self.failed(id, &res, false, true));
        }
        let mut updated = a.parsed.clone();
        updated["last_refresh"] = now();
        for field in ["access_token", "id_token", "refresh_token"] {
            if !text(&tokens[field]).is_empty() {
                updated["tokens"][field] = tokens[field].clone()
            }
        }
        let next = Auth::parse(serde_json::to_string_pretty(&updated)?)
            .map_err(|_| self.failed(id, &res, true, true))?;
        if next.key() != a.key() {
            return Err(self.failed(id, &res, true, true));
        }
        self.pending = Some((id.to_string(), a.raw.clone(), next));
        self.flush()?;
        self.store.saved(id)
    }
    pub fn online(&mut self, id: &str, query: Query) -> Result<V> {
        self.online_with(
            id,
            query,
            cfg!(windows).then_some(Self::desktop_quota as DesktopReader),
            |a| http(&json!([QUOTA, "GET", headers(a)])),
        )
    }
    fn online_with(
        &mut self,
        id: &str,
        query: Query,
        desktop: Option<DesktopReader>,
        mut get: impl FnMut(&Auth) -> Result<V>,
    ) -> Result<V> {
        self.flush()?;
        let i = self.store.pos(id)?;
        let row = &self.store.rows()[i];
        if row["needsReauth"] == true {
            return Err("此账号需要重新登录。".into());
        }
        // HTTP throttling must not suppress verification of the current
        // account on the local desktop pipe. Recovery never falls back to
        // HTTP for that account. Standby probes still respect both backoffs.
        let desktop_only = query == Query::DesktopPoll
            || (query == Query::Recovery
                && desktop.is_some()
                && self.store.index["activeAccountId"] == id);
        if !desktop_only
            && (self.schedule.backoff > ms()
                || row["onlineQuotaStatus"]["retryAt"].as_i64().unwrap_or(0) > ms())
        {
            return Err("请稍后重试。".into());
        }
        let (mut auth, active) = self.context(id)?;
        // A queued desktop poll must never turn into a standby request after a switch.
        if query == Query::DesktopPoll && (!active || desktop.is_none()) {
            return Err("账号状态已改变。".into());
        }
        let keep = query == Query::KeepAlive;
        if active && keep {
            return Ok(V::Null);
        }
        if !keep {
            self.schedule.attempt = now()
        }
        let renew = !active && due(&auth);
        if renew {
            auth = self.renew(id, &auth)?
        }
        if keep {
            return Ok(V::Null);
        }
        let workspace = text(&auth.identity["userId"]).to_string();
        if workspace.is_empty() {
            return Err("账号身份不完整。".into());
        }
        let desktop_quota = if let Some(read) = desktop.filter(|_| active) {
            match read(self, &workspace) {
                Ok(q) => Some(q),
                // The frequent poll is desktop-only. Recovery must verify what
                // the running Codex instance sees before continuing a task.
                Err(e) if !matches!(query, Query::Manual | Query::Scheduled) => return Err(e),
                Err(_) => {
                    self.ensure_current_context(id, &auth, active)?;
                    None
                }
            }
        } else {
            None
        };
        let mut q = if let Some(q) = desktop_quota {
            q
        } else {
            let mut res = get(&auth);
            if res.as_ref().is_err()
                || res.as_ref().is_ok_and(|v| {
                    matches!(v["status"].as_i64(), Some(408 | 500 | 502 | 503 | 504))
                        && v["headers"]["retry-after"].is_null()
                })
            {
                self.ensure_current_context(id, &auth, active)?;
                res = get(&auth);
            }
            if active && !res.as_ref().is_ok_and(|r| r["status"] == 200) {
                // A late 401 for an old login must not mark a new login revoked.
                self.ensure_current_context(id, &auth, true)?;
            }
            let mut res =
                res.map_err(|e| self.failed(id, &json!({"network":e.code}), false, false))?;
            if res["status"] == 401 && !renew && !active {
                auth = self.renew(id, &auth)?;
                res = get(&auth)
                    .map_err(|e| self.failed(id, &json!({"network":e.code}), false, false))?
            }
            if res["status"] != 200 {
                return Err(self.failed(id, &res, revoked(&res, false), false));
            }
            quota::usage(&body(&res)?, &workspace, ms())?
        };
        if query == Query::Manual && !active && q["resetCredits"].is_null() {
            if let Ok(r) = http(&json!([RESET, "GET", headers(&auth)])) {
                if r["status"] == 200 {
                    let data = body(&r).unwrap_or_default();
                    if ["account_id", "accountId"]
                        .iter()
                        .all(|k| data[*k].is_null() || data[*k] == workspace)
                    {
                        q["resetCredits"] = quota::reset(&data, ms(), "online-account")
                    }
                }
            }
        }
        self.ensure_current_context(id, &auth, active)?;
        q["identityKey"] = json!(auth.key());
        q["authFingerprint"] = json!(hash(&auth.raw));
        self.store.edit(|idx| {
            let r = &mut idx["accounts"][i];
            if time(&r["quotaSnapshot"]["checkedAt"]) > time(&q["checkedAt"]) {
                return Err("账号额度已更新。".into());
            }
            if r["autoResetAttempt"]["accountId"] == workspace && quota::available(&q) == Some(true)
            {
                r["autoResetAttempt"]["status"] = json!("verified");
            }
            r["quotaSnapshot"] = q.clone();
            r["quotaSnapshotUpdatedAt"] = q["checkedAt"].clone();
            r["onlineQuotaStatus"] = json!({
                "checkedAt": q["checkedAt"], "source": q["source"],
                "error": null, "lastFailure": r["onlineQuotaStatus"]["lastFailure"]
            });
            Ok(())
        })?;
        self.cache = None;
        Ok(q)
    }
    fn ensure_current_context(&mut self, id: &str, auth: &Auth, active: bool) -> Result<()> {
        let (fresh, is_live) = self.context(id)?;
        if fresh.raw != auth.raw || active != is_live {
            return Err("账号状态已改变，请重新检查。".into());
        }
        Ok(())
    }
    pub fn refresh_current_quota(&mut self) -> Result<V> {
        let live = self
            .store
            .current()
            .map_err(|_| Fail::from("未检测到当前登录账号。"))?;
        let i = self.store.find(&live.key()).ok_or("请先保存当前登录。")?;
        let id = text(&self.store.rows()[i]["id"]).to_owned();
        let result = self.check(&id, Query::Manual)?;
        // A successful check invalidates the cache. A failed one has already
        // read local logs, so avoid scanning the entire history a second time.
        let mut dashboard = self.quota(false)?;
        if result["refreshed"] != true {
            dashboard["refreshError"] = result["reason"].clone();
        }
        Ok(dashboard)
    }
    pub fn check(&mut self, id: &str, query: Query) -> Result<V> {
        let result = self.online(id, query);
        let out = match result {
            Ok(q) => {
                json!({"refreshed":true,"available":quota::available(&q),"reason":"在线额度已更新。"})
            }
            Err(e) => {
                let i = self.store.pos(id)?;
                let active = self
                    .store
                    .current()
                    .is_ok_and(|a| a.key() == key(&self.store.rows()[i]["identity"]));
                let previous = time(&self.store.rows()[i]["quotaSnapshot"]["checkedAt"]);
                let local = active
                    && self.quota(true).is_ok_and(|v| {
                        v["quota"]["source"] == "local" && time(&v["quota"]["checkedAt"]) > previous
                    });
                json!({"refreshed":local,"available":null,"reason":if local{"额度已刷新"}else{&e.message}})
            }
        };
        self.changed();
        Ok(out)
    }
    pub fn subscription(&mut self, id: &str) -> Result<()> {
        let i = self.store.pos(id)?;
        let row = &self.store.rows()[i];
        let sub = &row["subscription"];
        let until = time(&sub["activeUntil"]);
        let checked = time(&sub["checkedAt"]);
        if row["needsReauth"] == true
            || row["subscriptionStatus"]["retryAt"].as_i64().unwrap_or(0) > ms()
            || checked > 0
                && checked <= ms()
                && (until > ms() + 86400000
                    || ms() - checked < 86400000 && (until > ms() || until <= checked))
        {
            return Ok(());
        }
        let (a, _) = self.context(id)?;
        let work = text(&a.identity["userId"]);
        let tier = plan(&a.identity);
        if work.is_empty() || tier.is_empty() || tier == "free" {
            return Ok(());
        }
        let result = http(&json!([format!("{SUB}{work}"), "GET", headers(&a)])).unwrap_or_default();
        let data = body(&result).unwrap_or_default();
        let valid = result["status"] == 200
            && (data["account_id"].is_null() || data["account_id"] == work)
            && time(&data["active_until"]) > 0
            && plan(&json!({"planType":data["plan_type"]})) == tier;
        if self.context(id)?.0.raw != a.raw {
            return Ok(());
        }
        self.store.edit(|idx|{
        let r=&mut idx["accounts"][i];if valid{r["subscription"]=json!({"activeUntil":data["active_until"],"checkedAt":now(),"source":"online-subscription"})}
        r["subscriptionStatus"]=json!({"checkedAt":now(),"retryAt":if valid{0}else{ms()+retry(&result).max(3600000)}});Ok(())
    })?;
        self.changed();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Profile, tests::auth};
    use std::fs;

    fn fixture() -> (tempfile::TempDir, Core, String) {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            home: dir.path().join("home"),
            app_data: dir.path().join("app"),
            isolated: false,
            verify: false,
            vault: None,
        };
        let mut core = Core::new(
            None,
            profile,
            std::sync::mpsc::channel().0,
            Default::default(),
        );
        fs::create_dir_all(&core.store.home).unwrap();
        fs::create_dir_all(&core.store.root).unwrap();
        fs::write(core.store.home.join("auth.json"), auth("active")).unwrap();
        let row = core.store.current().unwrap().record("A");
        let id = text(&row["id"]).to_owned();
        core.store.index["activeAccountId"] = json!(id);
        core.store.rows_mut().push(row);
        (dir, core, id)
    }

    #[test]
    fn pending_conflict_preserves_both_sessions_and_does_not_block_later_calls() {
        let (_dir, mut core, id) = fixture();
        #[cfg(target_os = "macos")]
        {
            core.store.profile.vault =
                Some(crate::crypto::Vault::from_secret(b"test-refresh").unwrap());
        }
        let current = auth("active");
        let next = current.replace("synthetic-only", "rotated-only");
        let encrypted = core.store.seal(&current).unwrap();
        crate::data::mkdir(&core.store.root.join("accounts")).unwrap();
        crate::data::mkdir(&core.store.root.join("backups")).unwrap();
        fs::write(core.store.blob(&id), encrypted).unwrap();
        core.pending = Some((
            id.clone(),
            "previous".to_owned(),
            Auth::parse(next.clone()).unwrap(),
        ));
        assert!(core.flush().is_err());
        core.flush().unwrap();
        assert_eq!(core.store.saved(&id).unwrap().raw, current);
        let copy = fs::read_dir(core.store.root.join("backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let data = fs::read_to_string(copy.path()).unwrap();
        assert!(!data.contains("rotated-only"));
        assert_eq!(core.store.unseal(&data).unwrap(), next);
    }
    fn closed(_: &mut Core, _: &str) -> Result<V> {
        Err("Codex closed".into())
    }

    fn usage() -> V {
        json!({"account_id":"test-workspace", "rate_limit":{
            "primary_window":{"used_percent":57,"limit_window_seconds":18000,"reset_after_seconds":100},
            "secondary_window":{"used_percent":10,"limit_window_seconds":604800,"reset_after_seconds":200}
        }})
    }

    #[test]
    fn missing_reset_count_does_not_reuse_previous_balance() {
        let (_dir, mut core, id) = fixture();
        for count in [json!(1), V::Null, json!(0)] {
            let mut data = usage();
            if !count.is_null() {
                data["rate_limit_reset_credits"] = json!({"available_count":count});
            }
            let live = core
                .online_with(&id, Query::Scheduled, Some(closed), |_| {
                    Ok(json!({"status":200,"text":data.to_string()}))
                })
                .unwrap();
            let view = quota::public(&core.store.rows()[0]);
            if count.is_null() {
                assert!(live["resetCredits"].is_null());
                assert!(core.store.rows()[0]["quotaSnapshot"]["resetCredits"].is_null());
                assert!(view["resetCredits"].is_null());
            } else {
                assert_eq!(view["resetCredits"]["availableCount"], count);
                assert_eq!(view["resetCredits"]["source"], "online-account");
            }
        }
    }

    #[test]
    fn closed_desktop_allows_read_only_manual_and_scheduled_queries() {
        let (_dir, mut core, id) = fixture();
        for query in [Query::Manual, Query::Scheduled] {
            let result = core
                .online_with(&id, query, Some(closed), |a| {
                    assert_eq!(a.raw, auth("active"));
                    Ok(json!({"status":200,"text":usage().to_string()}))
                })
                .unwrap();
            assert_eq!(result["source"], "online-account");
            let view = quota::public(&core.store.rows()[0]);
            assert_eq!(view["session"]["usedPercent"], 57.0);
            assert_eq!(view["weekly"]["usedPercent"], 10.0);
            assert_eq!(core.store.current().unwrap().raw, auth("active"));
            assert!(!core.store.blob(&id).exists());
        }
        let before = core.store.rows()[0]["quotaSnapshot"].clone();
        assert!(core
            .online_with(&id, Query::Manual, Some(closed), |_| Ok(
                json!({"status":401})
            ))
            .is_err());
        assert_eq!(core.store.rows()[0]["quotaSnapshot"], before);
        assert_ne!(core.store.rows()[0]["needsReauth"], true);
        assert_eq!(core.store.current().unwrap().raw, auth("active"));
    }

    #[test]
    fn timeout_and_service_error_have_distinct_statuses() {
        for (code, status) in [("timeout", V::Null), ("http", json!(503))] {
            let (_dir, mut core, id) = fixture();
            let err = core
                .online_with(&id, Query::Scheduled, Some(closed), |_| {
                    if status.is_null() {
                        Err(Fail::new("NETWORK_TIMEOUT", "test"))
                    } else {
                        Ok(json!({"status":status}))
                    }
                })
                .unwrap_err();
            let stored = &core.store.rows()[0]["onlineQuotaStatus"];
            assert_eq!(stored["code"], code);
            assert_eq!(stored["httpStatus"], status);
            assert_eq!(err.message.contains("超时"), code == "timeout");
        }
    }

    #[test]
    fn network_failure_preserves_cached_windows_and_respects_backoff() {
        let (_dir, mut core, id) = fixture();
        let before = core
            .online_with(&id, Query::Manual, Some(closed), |_| {
                Ok(json!({"status":200,"text":usage().to_string()}))
            })
            .unwrap();
        let mut calls = 0;
        for _ in 0..2 {
            assert!(core
                .online_with(&id, Query::Scheduled, Some(closed), |_| {
                    calls += 1;
                    Err("offline".into())
                })
                .is_err());
        }
        assert_eq!(
            calls, 2,
            "one retry on the first check, none during backoff"
        );
        assert_eq!(core.store.rows()[0]["quotaSnapshot"], before);
        assert_eq!(core.store.rows()[0]["onlineQuotaStatus"]["code"], "network");
        let dashboard = core.refresh_current_quota().unwrap();
        assert!(dashboard["refreshError"].is_string());
        assert_eq!(dashboard["quota"]["checkedAt"], before["checkedAt"]);
    }

    #[test]
    fn desktop_poll_and_recovery_never_substitute_a_web_response() {
        let (_dir, mut core, id) = fixture();
        let no_network = |_: &Auth| -> Result<V> { panic!("unexpected network request") };
        for query in [Query::DesktopPoll, Query::Recovery] {
            assert!(core
                .online_with(&id, query, Some(closed), no_network)
                .is_err());
        }
        let running = |_: &mut Core, workspace: &str| {
            let mut q = quota::usage(&usage(), workspace, ms())?;
            q["source"] = json!("local-desktop");
            Ok(q)
        };
        let q = core
            .online_with(&id, Query::Manual, Some(running), no_network)
            .unwrap();
        assert_eq!(q["source"], "local-desktop");
        core.schedule.backoff = ms() + 60_000;
        let q = core
            .online_with(&id, Query::DesktopPoll, Some(running), no_network)
            .unwrap();
        assert_eq!(q["source"], "local-desktop");
        let verified = core
            .online_with(&id, Query::Recovery, Some(running), no_network)
            .unwrap();
        assert_eq!(verified["source"], "local-desktop");
        assert!(core
            .online_with(&id, Query::Recovery, None, no_network)
            .is_err());
        assert!(core
            .online_with(&id, Query::Scheduled, Some(closed), no_network)
            .is_err());
    }

    #[test]
    fn changed_login_or_workspace_cannot_replace_the_snapshot() {
        let (_dir, mut core, id) = fixture();
        let mut wrong = usage();
        wrong["account_id"] = json!("other");
        assert!(core
            .online_with(&id, Query::Manual, Some(closed), |_| {
                Ok(json!({"status":200,"text":wrong.to_string()}))
            })
            .is_err());
        let path = core.store.home.join("auth.json");
        for status in [200, 401] {
            fs::write(&path, auth("active")).unwrap();
            assert!(core
                .online_with(&id, Query::Manual, Some(closed), |_| {
                    fs::write(&path, auth("changed")).unwrap();
                    let body = if status == 401 {
                        json!({"error":"token_revoked"})
                    } else {
                        usage()
                    };
                    Ok(json!({"status":status,"text":body.to_string()}))
                })
                .is_err());
        }
        assert!(core.store.rows()[0]["quotaSnapshot"].is_null());
        assert_ne!(core.store.rows()[0]["needsReauth"], true);
    }
}
