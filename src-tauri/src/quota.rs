use crate::{auth::*, data, engine::Core, Result};
use regex::Regex;
use serde_json::{json, Value as V};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};
fn pick<'a>(v: &'a V, keys: &[&str]) -> &'a V {
    keys.iter()
        .find_map(|k| v.get(k).filter(|v| !v.is_null()))
        .unwrap_or(&V::Null)
}
fn num(v: &V) -> Option<f64> {
    v.as_f64()
        .or_else(|| text(v).parse().ok())
        .filter(|v| v.is_finite())
}
pub fn reset(r: &V, t: i64, source: &str) -> V {
    let x = pick(r, &["available_count", "availableCount"]);
    let Some(n) = x.as_u64().or_else(|| text(x).parse().ok()) else {
        return V::Null;
    };
    let cards=r["credits"].as_array().map(|v|v.iter().filter(|c|c.is_object()).map(|c|{
    let raw=pick(c,&["expiresAt","expires_at"]);
    json!({"expiresAt":num(raw).or_else(||(time(raw)>0).then(||time(raw) as f64/1000.0)),"status":c["status"].as_str()})
 }).collect::<Vec<_>>());
    json!({"source":source,"checkedAt":iso(t),"availableCount":n,"credits":cards})
}
fn bucket(raw: &V, id: &str, t: i64, online: bool) -> V {
    let mut unknown = false;
    let mut session = V::Null;
    let mut weekly = V::Null;
    for (name, alt) in [
        ("primary", "primary_window"),
        ("secondary", "secondary_window"),
    ] {
        let w = pick(raw, &[alt, name]);
        if w.is_null() {
            continue;
        }
        let read = |keys: &[&str]| {
            let v = pick(w, keys);
            if online {
                v.as_f64()
            } else {
                num(v)
            }
        };
        let used = read(&["used_percent", "usedPercent"]).filter(|v| (0.0..=100.).contains(v));
        let span = read(&["window_minutes", "windowDurationMins", "windowMinutes"])
            .or_else(|| read(&["limit_window_seconds"]).map(|s| s / 60.))
            .filter(|v| *v > 0.);
        let reset = read(&["reset_at", "resets_at", "resetsAt"]).or_else(|| {
            read(&["reset_after_seconds"])
                .filter(|v| *v >= 0.)
                .map(|v| (t / 1000) as f64 + v)
        });
        unknown |= used.is_none() || span.is_none() || reset.is_none();
        if used.is_none() && span.is_none() && reset.is_none() {
            continue;
        }
        let item = json!({"usedPercent":used,"windowMinutes":span,"resetsAt":reset,"checkedAt":iso(t),"estimateBaseAt":iso(t)});
        if span.map_or(name == "secondary", |m| m >= 10080.) {
            if weekly.is_null() {
                weekly = item
            } else {
                unknown = true
            }
        } else if session.is_null() {
            session = item
        } else {
            unknown = true
        }
    }
    for k in ["allowed", "limit_reached"] {
        unknown |= !raw[k].is_null() && !raw[k].is_boolean()
    }
    let credits = &raw["credits"];
    let source = if online { "online-account" } else { "local" };
    json!({"schemaVersion":2,"limitId":id,"label":pick(raw,&["limit_name","limitName"]).as_str().unwrap_or(id).chars().take(120).collect::<String>(),
 "source":source,"checkedAt":iso(t),"session":session,"weekly":weekly,"unknownWindow":unknown,"allowed":raw["allowed"].as_bool(),"limitReached":raw["limit_reached"].as_bool(),
 "credits":credits.as_object().map(|_|json!({"balance":credits["balance"],"unlimited":credits["unlimited"],"hasCredits":pick(credits,&["hasCredits","has_credits"])})),
 "planType":pick(raw,&["planType","plan_type"]),"resetCredits":reset(pick(raw,&["rate_limit_reset_credits","rateLimitResetCredits"]),t,source),"error":null})
}
pub fn usage(v: &V, work: &str, t: i64) -> Result<V> {
    let user = pick(v, &["account_id", "accountId"]);
    if !user.is_null() && *user != work {
        return Err("额度响应工作区与保存账号不一致。".into());
    }
    let map = pick(v, &["rateLimitsByLimitId", "rate_limits_by_limit_id"]);
    let mut main = pick(v, &["rate_limit", "rateLimits", "rate_limits"]).clone();
    if main.is_null() {
        main = map["codex"].clone()
    }
    if !main.is_object() {
        return Err("官方响应缺少普通 Codex 额度。".into());
    }
    for k in [
        "plan_type",
        "planType",
        "credits",
        "rate_limit_reset_credits",
        "rateLimitResetCredits",
    ] {
        if !v[k].is_null() {
            main[k] = v[k].clone()
        }
    }
    let mut q = bucket(&main, "codex", t, true);
    let mut extra = vec![];
    if !map.is_null() {
        for (k, r) in map.as_object().ok_or("额外额度格式无效。")? {
            if k == "codex" {
                continue;
            }
            if !r.is_object() {
                return Err("额外额度格式无效。".into());
            }
            extra.push(bucket(r, k, t, true))
        }
    }
    if !v["additional_rate_limits"].is_null() {
        for r in v["additional_rate_limits"]
            .as_array()
            .ok_or("额外额度格式无效。")?
        {
            let id = text(pick(r, &["metered_feature", "limit_id", "limit_name"]));
            if id.is_empty() || !r["rate_limit"].is_object() {
                return Err("额外额度数据不完整。".into());
            }
            let mut b = bucket(&r["rate_limit"], id, t, true);
            b["label"] = json!(r["limit_name"].as_str().unwrap_or(id));
            b["meteredFeature"] = r["metered_feature"].clone();
            extra.push(b)
        }
    }
    q["additional"] = V::Array(extra);
    q["accountId"] = json!(work);
    Ok(q)
}
pub fn available(q: &V) -> Option<bool> {
    let mut unknown = false;
    for b in std::iter::once(q).chain(q["additional"].as_array().into_iter().flatten()) {
        if b["allowed"] == false || b["limitReached"] == true {
            return Some(false);
        }
        unknown |= b["unknownWindow"] == true || b["session"].is_null() && b["weekly"].is_null();
        for w in [&b["session"], &b["weekly"]]
            .into_iter()
            .filter(|w| !w.is_null())
        {
            if w["resetsAt"].as_f64().unwrap_or(0.) * 1000. <= ms() as f64
                || !w["usedPercent"].is_number()
            {
                unknown = true
            } else if w["usedPercent"].as_f64().unwrap_or(0.) >= 98. {
                return Some(false);
            }
        }
    }
    (!unknown).then_some(true)
}
pub fn public(row: &V) -> V {
    let q = &row["quotaSnapshot"];
    let i = &row["identity"];
    if q["schemaVersion"] != 2
        || q["source"] == "online"
        || !plan(q).is_empty() && !plan(i).is_empty() && plan(i) != plan(q)
    {
        return V::Null;
    }
    if q["source"] == "online-account"
        && (q["identityKey"] != key(i)
            || q["accountId"] != i["userId"]
            || !q["authFingerprint"].is_string())
    {
        return V::Null;
    }
    let mut view = select(
        q,
        &[
            "schemaVersion",
            "limitId",
            "label",
            "source",
            "checkedAt",
            "session",
            "weekly",
            "credits",
            "resetCredits",
            "planType",
            "additional",
            "error",
            "allowed",
            "limitReached",
            "unknownWindow",
        ],
    );
    for k in ["session", "weekly"] {
        if view[k].is_object() {
            view[k] = select(
                &view[k],
                &[
                    "usedPercent",
                    "windowMinutes",
                    "resetsAt",
                    "checkedAt",
                    "estimateBaseAt",
                ],
            )
        }
    }
    view
}
#[derive(Default)]
struct Collected {
    buckets: BTreeMap<String, V>,
    reset: V,
}
fn log_identity(body: &str, ident: &V) -> Option<bool> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"user\.(account_id|email)="?([^"\s]+)"#).unwrap());
    let mut matched = None;
    for cap in TAG.captures_iter(body) {
        // A shared email cannot override a different workspace tag.
        let field = if &cap[1] == "email" {
            "email"
        } else {
            "userId"
        };
        if !text(&ident[field]).eq_ignore_ascii_case(&cap[2]) {
            return Some(false);
        }
        matched = Some(true);
    }
    matched
}

impl Collected {
    fn add(&mut self, p: &V, t: i64) {
        let mut rows = vec![];
        if let Some(m) = pick(p, &["rateLimitsByLimitId", "rate_limits_by_limit_id"]).as_object() {
            rows.extend(m.iter().map(|(id, r)| (id.as_str(), r)))
        }
        let rate = pick(p, &["rate_limits", "rateLimits"]);
        if rate.is_object() {
            rows.push((
                pick(rate, &["limit_id", "limitId"])
                    .as_str()
                    .unwrap_or("codex"),
                rate,
            ))
        }
        let c = reset(
            pick(p, &["rate_limit_reset_credits", "rateLimitResetCredits"]),
            t,
            "local",
        );
        if !c.is_null() && time(&self.reset["checkedAt"]) < t {
            self.reset = c
        }
        for (id, r) in rows {
            let mut b = bucket(r, id, t, false);
            if b["planType"].is_null() {
                b["planType"] = pick(p, &["plan_type", "planType"]).clone()
            }
            if b["credits"].is_null() && p["credits"].is_object() {
                b["credits"] = bucket(p, id, t, false)["credits"].take()
            }
            if !b["resetCredits"].is_null() && time(&self.reset["checkedAt"]) < t {
                self.reset = b["resetCredits"].clone()
            }
            if b["session"].is_null() && b["weekly"].is_null() && b["credits"].is_null() {
                continue;
            }
            if self
                .buckets
                .get(id)
                .is_none_or(|old| time(&old["checkedAt"]) < t)
            {
                self.buckets.insert(id.to_string(), b);
            }
        }
    }
    fn sqlite(&mut self, home: &Path, ident: &V, since: i64) -> Result<()> {
        let db = data::readonly(&data::database(home, "logs")?)?;
        let mut stmt=db.prepare("SELECT ts,feedback_log_body FROM logs WHERE ts>=? AND (feedback_log_body LIKE '%codex.rate_limits%' OR feedback_log_body LIKE '%usage_limit_reached%' OR feedback_log_body LIKE '%rateLimitResetCredits%' OR feedback_log_body LIKE '%rate_limit_reset_credits%') ORDER BY ts DESC,id DESC LIMIT 1000")?;
        let mut rows = stmt.query([since / 1000])?;
        let mut tagged = false;
        let mut valid = vec![];
        while let Some(row) = rows.next()? {
            let t = row.get::<_, i64>(0)?.saturating_mul(1000);
            let body: String = row.get(1)?;
            let matched = log_identity(&body, ident);
            tagged |= matched.is_some();
            let Some((_, s)) = body
                .split_once("Received message ")
                .or_else(|| body.split_once("websocket event: "))
            else {
                continue;
            };
            let Some(start) = s.find('{') else { continue };
            let Some(Ok(v)) = serde_json::Deserializer::from_str(&s[start..])
                .into_iter::<V>()
                .next()
            else {
                continue;
            };
            valid.push((matched, t, v))
        }
        for (matched, t, v) in valid {
            if tagged && matched != Some(true) {
                continue;
            }
            if v["type"] == "codex.rate_limits" {
                self.add(&v, t)
            } else if v["method"] == "account/rateLimits/updated" {
                self.add(&v["params"], t)
            } else if cfg!(windows)
                && v["type"] == "error"
                && v["error"]["type"] == "usage_limit_reached"
                && !self.buckets.contains_key("codex")
            {
                let win = |k: &str| {
                    let get = |suffix: &str| num(&v["headers"][format!("x-codex-{k}-{suffix}")]);
                    json!({"used_percent":get("used-percent"),"window_minutes":get("window-minutes"),"resets_at":get("reset-at").or_else(||get("reset-after-seconds").map(|n|n+(t/1000)as f64))})
                };
                self.add(&json!({"rate_limits":{"primary":win("primary"),"secondary":win("secondary"),"plan_type":v["error"]["plan_type"]}}),t);
                if let Some(b) = self.buckets.get_mut("codex") {
                    b["source"] = json!("local-error")
                }
            }
        }
        Ok(())
    }
    fn finish(mut self) -> V {
        let Some(mut q) = self.buckets.remove("codex") else {
            return V::Null;
        };
        q["additional"] = V::Array(self.buckets.into_values().collect());
        q["resetCredits"] = self.reset;
        q
    }
}
fn walk(dir: &Path, files: &mut Vec<(i64, PathBuf)>, since: i64, depth: u8) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for f in entries.flatten() {
        let Ok(ty) = f.file_type() else { continue };
        if ty.is_dir() {
            walk(&f.path(), files, since, depth - 1);
            continue;
        }
        let name = f.file_name();
        let s = name.to_string_lossy();
        if !ty.is_file()
            || !s.starts_with("rollout-")
            || ![".jsonl", ".jsonl.gz", ".jsonl.zst"]
                .iter()
                .any(|x| s.ends_with(x))
        {
            continue;
        }
        if let Ok(t) = f.metadata().and_then(|m| m.modified()) {
            let t = chrono::DateTime::<chrono::Utc>::from(t).timestamp_millis();
            if t >= since {
                files.push((t, f.path()))
            }
        }
    }
}
impl Core {
    pub fn quota(&mut self, force: bool) -> Result<V> {
        let live = self.store.current().ok();
        let i = live.as_ref().and_then(|a| self.store.find(&a.key()));
        let row = i.map_or(V::Null, |i| self.store.rows()[i].clone());
        let since = time(&row["lastSwitchedAt"]);
        let cache_key = format!("{}:{}:{}", row["id"], since, row["quotaSnapshotUpdatedAt"]);
        if let Some((k, t, data)) = &self.cache {
            if !force && *k == cache_key && ms() - t < 2500 {
                return Ok(data.clone());
            }
        }
        let mut local = Collected::default();
        let cached = public(&row);
        let mut q = V::Null;
        if let Some(i) = i {
            let cutoff = if since == 0 {
                ms() - 14 * 86400000
            } else {
                since
            };
            let _ = local.sqlite(&self.store.home, &row["identity"], cutoff);
            if !local.buckets.contains_key("codex") && since > 0 || cfg!(windows) && since > 0 {
                let mut files = vec![];
                for dir in ["sessions", "archived_sessions"] {
                    walk(&self.store.home.join(dir), &mut files, since, 8)
                }
                files.sort_by_key(|a| std::cmp::Reverse(a.0));
                let mut remaining = 128 * 1024 * 1024;
                for (_, path) in files.into_iter().take(if cfg!(windows) { 16 } else { 5 }) {
                    if remaining == 0 {
                        break;
                    }
                    if let Ok(V::Array(rows)) = data::rollout(&path, &mut remaining) {
                        for r in rows {
                            let t = time(&r["timestamp"]);
                            if t >= since {
                                local.add(&r["payload"], t)
                            }
                        }
                    }
                }
            }
            #[cfg(windows)]
            if !self.store.profile.isolated {
                let browser = crate::cache::credits(&self.store.profile.app_data, &row["identity"]);
                if time(&browser["checkedAt"]) > time(&local.reset["checkedAt"]) {
                    local.reset = browser
                }
            }
            let reset = local.reset.clone();
            let mut latest = local.finish();
            if !plan(&latest).is_empty()
                && !plan(&row["identity"]).is_empty()
                && plan(&latest) != plan(&row["identity"])
            {
                latest = V::Null
            }
            if !latest.is_null() && time(&latest["checkedAt"]) >= time(&cached["checkedAt"]) {
                q = latest
            } else if !cached.is_null() {
                q = row["quotaSnapshot"].clone()
            }
            if !reset.is_null() && q.is_null() {
                q = json!({"schemaVersion":2,"source":"local","checkedAt":reset["checkedAt"]})
            }
            if q.is_object() {
                for x in [&reset, &cached["resetCredits"]] {
                    if time(&x["checkedAt"]) > time(&q["resetCredits"]["checkedAt"]) {
                        q["resetCredits"] = x.clone()
                    }
                }
                if q != row["quotaSnapshot"]
                    && self
                        .store
                        .current()
                        .is_ok_and(|a| a.key() == key(&row["identity"]))
                {
                    self.store.edit(|idx| {
                        idx["accounts"][i]["quotaSnapshot"] = q;
                        idx["accounts"][i]["quotaSnapshotUpdatedAt"] = now();
                        Ok(())
                    })?;
                    let _ = self.menu();
                }
                q = public(&self.store.rows()[i]);
                if time(&q["checkedAt"]) < since && q["source"] != "online-account" {
                    q["source"] = json!("account-cache");
                    q["error"] =
                        json!("当前账号切换后还没有新的额度快照，显示此账号上次保存的快照。")
                }
            }
        }
        if q.is_null() {
            q = json!({"source":"unavailable","checkedAt":now(),"session":null,"weekly":null,"credits":null,"error":if live.is_none(){"未检测到当前登录账号，暂不显示本机历史额度。"}else{"暂未读取到当前账号的额度快照。"}})
        }
        let result = json!({"quota":q,"scope":{"since":row["lastSwitchedAt"]}});
        self.cache = Some((cache_key, ms(), result.clone()));
        Ok(result)
    }
}

#[cfg(test)]
mod attribution_tests {
    use super::*;
    #[test]
    fn matching_email_never_overrides_a_different_workspace() {
        let identity = json!({"email":"shared@example.com","userId":"workspace-a"});
        for line in [
            r#"user.account_id="workspace-b" user.email="shared@example.com""#,
            r#"user.email="shared@example.com" user.account_id="workspace-b""#,
        ] {
            assert_eq!(log_identity(line, &identity), Some(false));
        }
        assert_eq!(
            log_identity(
                "user.account_id=workspace-a user.email=shared@example.com",
                &identity
            ),
            Some(true)
        );
        assert_eq!(log_identity("untagged", &identity), None);
    }
}
