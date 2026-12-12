use crate::{
    auth::*,
    engine::Core,
    quota,
    services::{http, QUOTA, RESET, SUB, TOKEN},
    store::{atomic, read},
    Fail, Result,
};
use serde_json::{json, Value as V};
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
        let stored = self.store.saved(id)?;
        if &stored.raw != old && stored.raw != next.raw {
            return Err("续期期间凭据已变化，已停止写入。".into());
        }
        self.store.writable()?;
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
        let msg = if reauth {
            "官方已吊销此登录凭证，请在 Codex 中重新登录。"
        } else if uncertain {
            "续期结果不确定，稍后再试。"
        } else {
            "官方额度接口暂不可用，请稍后重试。"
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
            let _=self.store.edit(|idx|{
            let r=&mut idx["accounts"][i];let mut failure=json!({"source":"online-account","checkedAt":now(),"error":msg,"code":if reauth{"reauth"}else if uncertain{"timeout"}else{"http"},"httpStatus":status["status"],"retryAt":until});
            failure["lastFailure"]=failure.clone();r["onlineQuotaStatus"]=failure;
            if reauth{r["needsReauth"]=json!(true);r["reauthMarkedAt"]=now();r["reauthReason"]=json!(msg)}Ok(())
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
    pub fn online(&mut self, id: &str, manual: bool, keep: bool) -> Result<V> {
        self.flush()?;
        let i = self.store.pos(id)?;
        let row = &self.store.rows()[i];
        if row["needsReauth"] == true {
            return Err("此账号需要重新登录。".into());
        }
        if self.schedule.backoff > ms()
            || row["onlineQuotaStatus"]["retryAt"].as_i64().unwrap_or(0) > ms()
        {
            return Err("请稍后重试。".into());
        }
        let (mut auth, active) = self.context(id)?;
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
        let mut q = if cfg!(windows) && active {
            self.desktop_quota(&workspace)?
        } else {
            let get = |a: &Auth| http(&json!([QUOTA, "GET", headers(a)]));
            let mut res = get(&auth);
            if res.as_ref().is_err()
                || res.as_ref().is_ok_and(|v| {
                    matches!(v["status"].as_i64(), Some(408 | 500 | 502 | 503 | 504))
                        && v["headers"]["retry-after"].is_null()
                })
            {
                let (fresh, is_live) = self.context(id)?;
                if fresh.raw != auth.raw || is_live != active {
                    return Err("账号状态已改变。".into());
                }
                res = get(&auth);
            }
            let mut res = res.map_err(|_| self.failed(id, &V::Null, false, false))?;
            if res["status"] == 401 && !renew && !active {
                auth = self.renew(id, &auth)?;
                res = get(&auth)?
            }
            if res["status"] != 200 {
                return Err(self.failed(id, &res, revoked(&res, false), false));
            }
            quota::usage(&body(&res)?, &workspace, ms())?
        };
        if manual && !active && q["resetCredits"].is_null() {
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
        let (fresh, is_live) = self.context(id)?;
        if fresh.raw != auth.raw || active != is_live {
            return Err("账号状态已改变，请重新检查。".into());
        }
        q["identityKey"] = json!(auth.key());
        q["authFingerprint"] = json!(hash(&auth.raw));
        self.store.edit(|idx|{
        let r=&mut idx["accounts"][i];
        if time(&r["quotaSnapshot"]["checkedAt"])>time(&q["checkedAt"]){return Err("账号额度已更新。".into())}
        if r["autoResetAttempt"].is_object()&&r["autoResetAttempt"]["accountId"]==workspace&&quota::available(&q)==Some(true){r["autoResetAttempt"]["status"]=json!("verified")}
        r["quotaSnapshot"]=q.clone();r["quotaSnapshotUpdatedAt"]=q["checkedAt"].clone();
        r["onlineQuotaStatus"]=json!({"checkedAt":q["checkedAt"],"source":q["source"],"error":null,"lastFailure":r["onlineQuotaStatus"]["lastFailure"]});
        Ok(())
    })?;
        self.cache = None;
        Ok(q)
    }
    pub fn check(&mut self, id: &str, manual: bool) -> Result<V> {
        let result = self.online(id, manual, false);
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
                let local = active
                    && self
                        .quota(true)
                        .is_ok_and(|v| v["quota"]["source"] == "local");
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
