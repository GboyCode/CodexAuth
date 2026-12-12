// Credentials never implement Serialize. Only an allowlisted view crosses IPC.
use crate::{Fail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use uuid::Uuid;
pub fn ms() -> i64 {
    Utc::now().timestamp_millis()
}
pub fn iso(t: i64) -> V {
    json!(DateTime::from_timestamp_millis(t).map(|v| v.to_rfc3339_opts(SecondsFormat::Millis, true)))
}
pub fn now() -> V {
    iso(ms())
}
pub fn time(v: &V) -> i64 {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |t| t.timestamp_millis())
}
pub fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
pub fn uuid() -> String {
    Uuid::new_v4().to_string()
}
pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn drop_keys(v: &mut V, fields: &[&str]) {
    if let Some(o) = v.as_object_mut() {
        for k in fields {
            o.remove(*k);
        }
    }
}
pub fn select(v: &V, fields: &[&str]) -> V {
    let mut o = json!({});
    for f in fields {
        o[*f] = v[*f].clone()
    }
    o
}
pub fn plan(i: &V) -> String {
    match text(&i["planType"]).to_lowercase().as_str() {
        "team" => "business".into(),
        v => v.into(),
    }
}
fn first(values: &[&V]) -> V {
    values
        .iter()
        .find(|x| !text(x).is_empty())
        .map_or(V::Null, |v| (*v).clone())
}
pub fn key(i: &V) -> String {
    let person = first(&[&i["subject"], &i["email"]]);
    let user = text(&i["userId"]);
    match (text(&person), user) {
        ("", s) | (s, "") => s.to_string(),
        (p, w) => format!("{p}::{w}"),
    }
}
fn claims(token: &V) -> V {
    text(token)
        .split('.')
        .nth(1)
        .and_then(|s| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub struct Auth {
    pub raw: String,
    pub parsed: V,
    pub identity: V,
    pub expires: i64,
}
impl Auth {
    pub fn parse(raw: String) -> Result<Self> {
        let parsed: V = serde_json::from_str(&raw).map_err(|_| Fail::from("登录文件格式无效。"))?;
        let t = &parsed["tokens"];
        if parsed["auth_mode"] != "chatgpt"
            || text(&t["access_token"]).is_empty()
            || text(&t["refresh_token"]).is_empty()
        {
            return Err("需要有效的 Codex ChatGPT 登录。".into());
        }
        let a = claims(&t["access_token"]);
        let b = claims(&t["id_token"]);
        const CLAIM: &str = "https://api.openai.com/auth";
        let (x, y) = (&a[CLAIM], &b[CLAIM]);
        let both = |k: &str| first(&[&x[k], &y[k]]);
        let mut identity = json!({
        "email":first(&[&b["email"],&y["email"],&x["email"]]),
        "userId":first(&[&a["chatgpt_account_id"],&x["chatgpt_account_id"],&b["chatgpt_account_id"],&y["chatgpt_account_id"]]),
        "subject":first(&[&b["sub"],&a["sub"]]),"accountUserId":both("chatgpt_account_user_id"),
        "chatgptUserId":first(&[&both("chatgpt_user_id"),&both("user_id")]),"planType":both("chatgpt_plan_type"),"subscription":null});
        if key(&identity).is_empty() {
            return Err("无法识别账号。".into());
        }
        for item in [&a, &b] {
            let c = &item[CLAIM];
            let until = time(&c["chatgpt_subscription_active_until"]);
            let checked = time(&c["chatgpt_subscription_last_checked"]);
            if until > 0
                && identity["userId"].is_string()
                && identity["planType"].is_string()
                && first(&[&item["chatgpt_account_id"], &c["chatgpt_account_id"]])
                    == identity["userId"]
                && plan(&json!({"planType":c["chatgpt_plan_type"]})) == plan(&identity)
                && (item["sub"].is_null() || item["sub"] == identity["subject"])
                && (identity["subscription"].is_null()
                    || checked > time(&identity["subscription"]["checkedAt"]))
            {
                identity["subscription"] = json!({"activeUntil":iso(until),"checkedAt":if checked>0{iso(checked)}else{V::Null},"source":"auth-claims"});
            }
        }
        Ok(Self {
            raw,
            parsed,
            identity,
            expires: a["exp"].as_i64().unwrap_or(0).saturating_mul(1000),
        })
    }
    pub fn key(&self) -> String {
        key(&self.identity)
    }
    pub fn label(&self, input: &str) -> V {
        if input.trim().is_empty() {
            first(&[
                &self.identity["email"],
                &self.identity["userId"],
                &self.identity["subject"],
            ])
        } else {
            json!(input.trim())
        }
    }
    pub fn record(&self, label: &str) -> V {
        let mut row = json!({"id":uuid(),"createdAt":now(),"displayName":self.label(label),"lastSwitchedAt":null});
        self.mark(&mut row, true);
        row
    }
    pub fn mark(&self, row: &mut V, trusted: bool) {
        let refresh = hash(text(&self.parsed["tokens"]["refresh_token"]));
        let rotated =
            row["refreshTokenFingerprint"].is_string() && row["refreshTokenFingerprint"] != refresh;
        if rotated {
            row["refreshTokenRotatedAt"] = now()
        }
        let mut ident = self.identity.clone();
        if key(&row["identity"]) != self.key() || plan(&row["identity"]) != plan(&ident) {
            drop_keys(
                row,
                &[
                    "subscription",
                    "subscriptionStatus",
                    "quotaSnapshot",
                    "quotaSnapshotUpdatedAt",
                    "onlineQuotaStatus",
                ],
            );
        } else if ident["subscription"].is_null()
            || time(&row["identity"]["subscription"]["checkedAt"])
                > time(&ident["subscription"]["checkedAt"])
        {
            ident["subscription"] = row["identity"]["subscription"].clone()
        }
        row["identity"] = ident;
        row["updatedAt"] = now();
        row["lastSyncedAt"] = now();
        row["lastRefresh"] = self.parsed["last_refresh"].clone();
        row["authFingerprint"] = json!(hash(&self.raw));
        row["refreshTokenFingerprint"] = json!(refresh);
        row["accessTokenExpiresAt"] = if self.expires > 0 {
            iso(self.expires)
        } else {
            V::Null
        };
        row["accessTokenExpired"] = if self.expires > 0 {
            json!(self.expires <= ms())
        } else {
            V::Null
        };
        if trusted {
            drop_keys(row, &["needsReauth", "reauthReason", "reauthMarkedAt"]);
            if row["onlineQuotaStatus"]["code"] == "reauth" {
                drop_keys(row, &["onlineQuotaStatus"])
            }
        }
    }
}
