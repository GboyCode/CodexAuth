use crate::{
    auth::*,
    engine::Core,
    online::{body, headers},
    services::{http, RESET},
    Result,
};
use serde_json::{json, Value as V};

fn window_key(q: &V) -> String {
    let pair = |w: &V| {
        if w.is_null() {
            V::Null
        } else {
            json!([
                w["windowMinutes"].as_f64().unwrap_or_default() as i64,
                w["resetsAt"].as_f64().unwrap_or_default() as i64
            ])
        }
    };
    json!([pair(&q["session"]), pair(&q["weekly"])]).to_string()
}
fn eligible(r: &V, q: &V) -> bool {
    let workspace = &r["identity"]["userId"];
    let tier = plan(&r["identity"]);
    let last = &r["autoResetAttempt"];
    if text(workspace).is_empty()
        || r["needsReauth"] == true
        || !matches!(tier.as_str(), "plus" | "business")
        || plan(q) != tier
        || q["accountId"] != *workspace
        || q["unknownWindow"] == true
        || q["resetCredits"]["availableCount"].as_u64().unwrap_or(0) == 0
        || q["weekly"]["windowMinutes"].as_f64().unwrap_or(0.) < 10080.
        || q["weekly"]["usedPercent"].as_f64() != Some(100.)
    {
        return false;
    }
    for w in [&q["session"], &q["weekly"]]
        .into_iter()
        .filter(|w| !w.is_null())
    {
        if !w["usedPercent"].is_number()
            || w["resetsAt"].as_f64().unwrap_or(0.) * 1000. <= ms() as f64
            || w["windowMinutes"].as_f64().unwrap_or(0.) <= 0.
        {
            return false;
        }
    }
    last.is_null()
        || last["accountId"] == *workspace
            && (last["status"] == "not-sent"
                || last["status"] == "verified"
                    && last["windowKey"].is_string()
                    && last["windowKey"] != window_key(q))
}
fn choose(data: &V) -> Option<V> {
    if data["available_count"].as_u64()? == 0 {
        return None;
    }
    data["credits"]
        .as_array()?
        .iter()
        .filter_map(|c| {
            let expires = match c.get("expires_at")? {
                V::Null => i64::MAX,
                d => time(d),
            };
            (expires > ms()
                && !text(&c["id"]).is_empty()
                && c["status"] == "available"
                && c["reset_type"] == "codex_rate_limits")
                .then(|| json!({"id":c["id"],"expires":expires}))
        })
        .min_by_key(|c| (c["expires"].as_i64(), text(&c["id"]).to_string()))
}
impl Core {
    pub fn card(&mut self, id: &str, q: &V) -> Result<V> {
        let row = &self.store.rows()[self.store.pos(id)?];
        if !cfg!(windows)
            || self.store.setting("autoResetOnWeeklyLimit") != true
            || !eligible(row, q)
        {
            return Err("不符合重置条件。".into());
        }
        let (a, active) = self.context(id)?;
        if active || q["authFingerprint"] != hash(&a.raw) {
            return Err("账号已改变。".into());
        }
        let res = http(&json!([RESET, "GET", headers(&a)]))?;
        let data = body(&res)?;
        if res["status"] != 200
            || ["account_id", "accountId"]
                .iter()
                .any(|k| !data[*k].is_null() && data[*k] != q["accountId"])
        {
            return Err("重置卡状态未确认。".into());
        }
        let mut credit = choose(&data).ok_or("未找到可用重置卡。")?;
        credit["windowKey"] = json!(window_key(q));
        Ok(credit)
    }
    pub fn redeem(&mut self, id: &str, q: &V, credit: &V, source: &str, batch: &V) -> Result<()> {
        if self.card(id, q)? != *credit {
            return Err("重置卡已变化。".into());
        }
        self.validate_batch(batch, true)?;
        let (a, active) = self.context(id)?;
        let i = self.store.pos(id)?;
        if active
            || q["authFingerprint"] != hash(&a.raw)
            || credit["expires"].as_i64().unwrap_or(0) <= ms()
            || !eligible(&self.store.rows()[i], q)
        {
            return Err("重置条件已变化。".into());
        }
        self.assert_active(source)?;
        let request = uuid();
        // Persist before dispatch. A timeout or crash must never consume a second credit.
        self.store.edit(|idx|{
        idx["accounts"][i]["autoResetAttempt"]=json!({"status":"pending","createdAt":now(),"accountId":q["accountId"],"creditId":credit["id"],"idempotencyKey":request,"windowKey":credit["windowKey"]});Ok(())
    })?;
        let mut h = headers(&a);
        h["Content-Type"] = json!("application/json");
        if let Err(err) = self.assert_active(source) {
            // No request left this process. Once sent, a timeout or non-2xx
            // is ambiguous and must never trigger an automatic second spend.
            self.store.edit(|idx| {
                idx["accounts"][i]["autoResetAttempt"]["status"] = json!("not-sent");
                Ok(())
            })?;
            return Err(err);
        }
        let response = http(&json!([
            format!("{RESET}/consume"),
            "POST",
            h,
            json!({"credit_id":credit["id"],"redeem_request_id":request}).to_string()
        ]))?;
        if !response["status"]
            .as_u64()
            .is_some_and(|s| (200..300).contains(&s))
        {
            return Err("重置卡状态未确认。".into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weekly_card_requires_new_window_and_verified_result() {
        let mut r = json!({"identity":{"userId":"demo","planType":"team"}});
        let mut q = json!({"accountId":"demo","planType":"business","resetCredits":{"availableCount":1},"weekly":{"windowMinutes":10080.0,"usedPercent":100,"resetsAt":4102444800.0}});
        assert!(eligible(&r, &q));
        assert_eq!(window_key(&q), "[null,[10080,4102444800]]");
        r["autoResetAttempt"] =
            json!({"accountId":"demo","status":"pending","windowKey":window_key(&q)});
        assert!(!eligible(&r, &q));
        r["autoResetAttempt"]["status"] = json!("verified");
        assert!(!eligible(&r, &q));
        q["weekly"]["resetsAt"] = json!(4102444900_i64);
        assert!(eligible(&r, &q));
        q["weekly"]["usedPercent"] = json!(99);
        assert!(!eligible(&r, &q));
    }
}
