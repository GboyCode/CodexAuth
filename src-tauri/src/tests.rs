use super::*;
use engine::{Engine, Event, Profile};
use serde_json::{json, Value};
fn fixture() -> (tempfile::TempDir, Engine) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("home")).unwrap();
    let profile = Profile {
        app_data: root.path().join("app"),
        home: root.path().join("home"),
        isolated: true,
        verify: false,
        #[cfg(target_os = "macos")]
        vault: Some(crypto::Vault::from_secret(b"isolated-test-secret").unwrap()),
        #[cfg(windows)]
        vault: None,
    };
    let engine = Engine::start(None, profile);
    (root, engine)
}
fn call(e: &Engine, op: &str, args: Value) -> Value {
    e.request(op, args)
        .blocking_recv()
        .unwrap()
        .unwrap_or_else(|s| panic!("{op}: {s}"))
}

#[test]
fn separate_installation_leaves_codexauth_and_client_settings_alone() {
    let (root, e) = fixture();
    let old = root.path().join("app/codex-auth-switcher");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("accounts.json"), "independent old profile").unwrap();
    let config = root.path().join("home/config.toml");
    let original = "cli_auth_credentials_store = \"keyring\"\n";
    fs::write(&config, original).unwrap();
    call(&e, "start", json!([]));
    let state = call(&e, "state:get", json!([false]));
    assert!(root.path().join("app/coding-auth/accounts").is_dir());
    assert_eq!(state["accounts"], json!([]));
    assert_eq!(
        fs::read_to_string(old.join("accounts.json")).unwrap(),
        "independent old profile"
    );
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
}

#[test]
fn tray_follows_the_last_panel_unless_pinned_and_persists_both_choices() {
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let settings = || call(&e, "state:get", json!([false]))["settings"].clone();
    let mode = |m: &str| {
        call(&e, "settings:update", json!([{"trayQuotaMode":m}]));
    };
    assert_eq!(settings()["trayQuotaMode"], "follow");
    assert_eq!(state::display_provider(&settings()), "codex");
    call(&e, "provider:select", json!(["gravity"]));
    assert_eq!(state::display_provider(&settings()), "gravity");
    mode("codex");
    assert_eq!(state::display_provider(&settings()), "codex");
    assert_eq!(settings()["lastProvider"], "gravity");
    mode("gravity");
    call(&e, "provider:select", json!(["codex"]));
    let saved: Value = serde_json::from_slice(
        &fs::read(root.path().join("app/coding-auth/accounts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["settings"]["lastProvider"], "codex");
    assert_eq!(state::display_provider(&saved["settings"]), "gravity");
    mode("follow");
    assert_eq!(state::display_provider(&settings()), "codex");
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
}

#[test]
fn startup() {
    let (_root, e) = fixture();
    call(&e, "start", json!([]));
    let state = call(&e, "state:get", json!([false]));
    assert_eq!(state["accounts"], json!([]));
    assert_eq!(state["version"], env!("CARGO_PKG_VERSION"));
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
}

use std::{fs, io::Write};
pub(crate) fn auth(name: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let token=format!("fake.{}.test",URL_SAFE_NO_PAD.encode(json!({"sub":name,"email":format!("{name}@example.test"),"https://api.openai.com/auth":{"chatgpt_account_id":"test-workspace","chatgpt_plan_type":"plus"}}).to_string()));
    json!({"auth_mode":"chatgpt","tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-only"}}).to_string()
}
#[test]
fn store_compatibility() {
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let store = root.path().join("app/coding-auth");
    let live = root.path().join("home/auth.json");
    let mut ids = vec![];
    for label in ["A", "B"] {
        fs::write(&live, auth(label)).unwrap();
        let s = call(&e, "account:import-current", json!([label]));
        assert!(!s.to_string().contains("synthetic-only"));
        ids.push(s["accounts"].as_array().unwrap().last().unwrap()["id"].clone());
    }
    assert_ne!(ids[0], ids[1]);
    for (id, name) in [(0, "A"), (1, "B")] {
        call(
            &e,
            "account:switch",
            json!([ids[id],{"restartCodex":false}]),
        );
        assert_eq!(fs::read_to_string(&live).unwrap(), auth(name));
        assert!(root.path().join("home/installation_id").is_file());
        assert!(!store.join("switch.pending").exists());
    }
    let s = call(&e, "account:reorder", json!([[ids[1], ids[0]]]));
    assert_eq!(s["accounts"][0]["displayName"], "B");
    assert_eq!(
        call(&e, "account:update", json!([ids[0],{"displayName":"test"}]))["accounts"][1]
            ["displayName"],
        "test"
    );
    assert_eq!(
        call(&e, "dashboard:all-accounts", json!([]))["accounts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        call(
            &e,
            "settings:update",
            json!([{"language":"en","autoRefreshQuota":false}])
        )["settings"]["language"],
        "en"
    );
    assert_eq!(
        call(&e, "quota:get", json!([{}]))["quota"]["source"],
        "unavailable"
    );
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
    let profile = || Profile {
        app_data: root.path().join("app"),
        home: root.path().join("home"),
        isolated: true,
        verify: false,
        #[cfg(target_os = "macos")]
        vault: Some(crypto::Vault::from_secret(b"isolated-test-secret").unwrap()),
        #[cfg(windows)]
        vault: None,
    };
    let before = fs::read(store.join("accounts.json")).unwrap();
    let check = Engine::start(
        None,
        Profile {
            verify: true,
            ..profile()
        },
    );
    assert_eq!(call(&check, "start", json!([]))["count"], 2);
    assert!(!store.join("before-tauri-v1").exists());
    assert_eq!(fs::read(store.join("accounts.json")).unwrap(), before);
    check.0.send(Event::Stop).unwrap();
    let e = Engine::start(None, profile());
    call(&e, "start", json!([]));
    assert_eq!(
        fs::read(store.join("before-tauri-v1/accounts.json")).unwrap(),
        before
    );
    let s = call(&e, "state:get", json!([false]));
    assert_eq!(s["accounts"][1]["displayName"], "test");
    assert_eq!(s["settings"]["language"], "en");
    let deleted = call(
        &e,
        "account:delete",
        json!([ids[0], {"active":false,"confirmation":"确认清除"}]),
    );
    assert_eq!(deleted["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(&live).unwrap(), auth("B"));
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
    let blob = fs::read_dir(store.join("accounts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&blob, "invalid ciphertext").unwrap();
    let before = fs::read(store.join("accounts.json")).unwrap();
    let e = Engine::start(None, profile());
    assert!(e
        .request("start", json!([]))
        .blocking_recv()
        .unwrap()
        .is_err());
    assert_eq!(fs::read(store.join("accounts.json")).unwrap(), before);
    assert_eq!(fs::read_to_string(&blob).unwrap(), "invalid ciphertext");
    e.0.send(Event::Stop).unwrap();
}
#[test]
fn portable_interop() {
    // Exported by 0.1.119 with fictional credentials and a test-only key.
    let data: Value = serde_json::from_str(include_str!("../fixtures/legacy-v1.json")).unwrap();
    let pass = "fictional-test-password";
    let payload = crypto::portable(false, &data["portable"], pass).unwrap();
    assert_eq!(payload["displayName"], "演示 🧪");
    assert!(crypto::portable(false, &data["portable"], "incorrect-password").is_err());
    let portable = crypto::portable(true, &payload, pass).unwrap();
    assert_eq!(crypto::portable(false, &portable, pass).unwrap(), payload);
    #[cfg(target_os = "macos")]
    {
        let vault = crypto::Vault::from_secret(b"isolated-test-secret").unwrap();
        let legacy = data["legacy"].as_str().unwrap();
        assert_eq!(vault.unprotect(legacy).unwrap(), "synthetic credential");
        assert_eq!(vault.protect("synthetic credential").unwrap(), legacy);
    }
    #[cfg(windows)]
    {
        // DPAPI binds ciphertext to the local user and cannot use a shared fixture.
        let vault = crypto::Vault::open(true).unwrap();
        let sealed = vault.protect("synthetic credential").unwrap();
        assert_eq!(vault.unprotect(&sealed).unwrap(), "synthetic credential");
    }
}
#[test]
fn interrupted_switch() {
    use sha2::{Digest, Sha256};
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let home = root.path().join("home");
    let store = root.path().join("app/coding-auth");
    let live = home.join("auth.json");
    fs::write(&live, auth("A")).unwrap();
    call(&e, "account:import-current", json!(["A"]));
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
    #[cfg(target_os = "macos")]
    let key = crypto::Vault::from_secret(b"isolated-test-secret").unwrap();
    #[cfg(windows)]
    let key = crypto::Vault::open(true).unwrap();
    let pending = json!({"version":1,"id":"uncommitted","home":home,"entries":[{"name":"auth.json","before":auth("A"),"afterHash":format!("{:x}",Sha256::digest(auth("B").as_bytes()))}]});
    let journal = store.join("switch.pending");
    fs::write(&journal, key.protect(&pending.to_string()).unwrap()).unwrap();
    fs::write(&live, auth("B")).unwrap();
    let e = Engine::start(
        None,
        Profile {
            app_data: root.path().join("app"),
            home,
            isolated: true,
            verify: false,
            vault: Some(key),
        },
    );
    call(&e, "start", json!([]));
    assert!(!journal.exists());
    assert_eq!(fs::read_to_string(&live).unwrap(), auth("A"));
    assert!(store.join("before-tauri-v1/switch.pending").is_file());
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
}

#[test]
fn read_only_quota_sources() {
    let dir = tempfile::tempdir().unwrap();

    let path = dir.path().join("sample.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE quotas(id INTEGER, label TEXT); INSERT INTO quotas VALUES(42,'demo')",
        )
        .unwrap();
    let db = data::readonly(&path).unwrap();
    let label: String = db
        .query_row("SELECT label FROM quotas WHERE id=?", [42], |r| r.get(0))
        .unwrap();
    assert_eq!(label, "demo");
    assert!(db.execute_batch("DELETE FROM quotas").is_err());
    let sample=json!({"type":"event_msg","timestamp":"2026-12-01T08:00:00Z","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":34}},"unrelated":"private"}}).to_string();
    let record = format!(
        "{}\n{}\n{}",
        sample.replace("event_msg", "response_item"),
        sample,
        sample
    );
    let mut gzip = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    gzip.write_all(record.as_bytes()).unwrap();
    for (ext, bytes) in [
        ("jsonl", record.as_bytes().to_vec()),
        ("gz", gzip.finish().unwrap()),
        ("zst", zstd::encode_all(record.as_bytes(), 1).unwrap()),
    ] {
        let path = dir.path().join(format!("sample.{ext}"));
        fs::write(&path, bytes).unwrap();
        let mut budget = 1024 * 1024;
        let rows = crate::data::rollout(&path, &mut budget).unwrap();
        assert_eq!(budget, 1024 * 1024 - record.len() as u64);
        if ext != "jsonl" {
            let mut too_small = 8;
            assert!(crate::data::rollout(&path, &mut too_small).is_err());
            assert_eq!(too_small, 0);
        }
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(
            rows[0]["payload"]["rate_limits"]["primary"]["used_percent"],
            34
        );
        assert!(!rows.to_string().contains("private"));
    }
}

#[test]
fn mismatched_store_stops_before_migration() {
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let home = root.path().join("home");
    let store = root.path().join("app/coding-auth");
    fs::write(home.join("auth.json"), auth("A")).unwrap();
    call(&e, "account:import-current", json!(["A"]));
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
    let blob = fs::read_dir(store.join("accounts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    #[cfg(target_os = "macos")]
    let key = crypto::Vault::from_secret(b"isolated-test-secret").unwrap();
    #[cfg(windows)]
    let key = crypto::Vault::open(true).unwrap();
    let wrong = key.protect(&auth("B")).unwrap();
    fs::write(&blob, &wrong).unwrap();
    let index = fs::read(store.join("accounts.json")).unwrap();
    let e = Engine::start(
        None,
        Profile {
            app_data: root.path().join("app"),
            home: home.clone(),
            isolated: true,
            verify: false,
            vault: Some(key),
        },
    );
    assert!(e
        .request("start", json!([]))
        .blocking_recv()
        .unwrap()
        .is_err());
    assert_eq!(fs::read(store.join("accounts.json")).unwrap(), index);
    assert_eq!(fs::read_to_string(&blob).unwrap(), wrong);
    assert_eq!(
        fs::read_to_string(home.join("auth.json")).unwrap(),
        auth("A")
    );
    assert!(!store.join("before-tauri-v1").exists());
    e.0.send(Event::Stop).unwrap();
}
#[test]
fn quota_requires_known_windows_and_correct_workspace() {
    let now = auth::ms();
    let mut d = json!({"account_id":"w","rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":604800,"reset_at":now/1000+1000}}});
    let q = quota::usage(&d, "w", now).unwrap();
    assert!(q["session"].is_null());
    assert_eq!(q["weekly"]["windowMinutes"].as_f64(), Some(10080.));
    assert_eq!(quota::available(&q), Some(true));
    assert!(quota::usage(&d, "other", now).is_err());
    d["additional_rate_limits"] = json!([{"limit_id":"model","rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":18000}}}]);
    assert_eq!(quota::available(&quota::usage(&d, "w", now).unwrap()), None);
    let w = &mut d["additional_rate_limits"][0]["rate_limit"]["primary_window"];
    w["reset_at"] = json!(now / 1000 + 2000);
    w["used_percent"] = json!(98);
    assert_eq!(
        quota::available(&quota::usage(&d, "w", now).unwrap()),
        Some(false)
    );
}
#[test]
fn native_failures_are_scoped_to_turn_and_goal_budget() {
    let mut turn =
        json!({"id":"n","status":"failed","completedAt":5,"error":{"message":"HTTP 429"}});
    let job = |t: &Value, g: &Value| jobs::from_turn("t", t, g, false, 4000);
    assert!(job(&turn, &Value::Null).is_none());
    turn["error"]["codexErrorInfo"] = json!("usageLimitExceeded");
    assert_eq!(jobs::id(&job(&turn, &Value::Null).unwrap()), "t:n");
    assert!(jobs::from_turn("t", &turn, &Value::Null, false, 5001).is_none());
    turn["error"] = json!({"codexErrorInfo":"unauthorized","message":"Your access token could not be refreshed because your refresh token was revoked."});
    assert_eq!(job(&turn, &Value::Null).unwrap()["authRevoked"], true);
    let goal = json!({"status":"usageLimited","updatedAt":4600,"goalId":"g","tokenBudget":500,"tokensUsed":500});
    assert!(job(&turn, &goal).is_none());
    turn["status"] = json!("completed");
    assert!(job(&turn, &Value::Null).is_none());
    assert_eq!(
        jobs::from_turn("t", &turn, &Value::Null, true, 4000).unwrap()["switchOnly"],
        true
    );
}
#[test]
fn configuration_keeps_comments_tables_and_newlines() {
    let raw="\u{feff}cli_auth_credentials_store = 'keyring' # keep\r\n[custom]\r\ncli_auth_credentials_store = 'other'\r\n";
    let next = store::config(raw).unwrap();
    assert_eq!(next, raw.replace("'keyring'", "\"file\""));
    assert_eq!(store::config(&next).unwrap(), next);
    assert!(store::config("[broken").is_err());
}
#[test]
fn login_url_is_limited_to_official_and_loopback() {
    assert!(login::official("https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback").is_ok());
    for u in [
        "http://auth.openai.com",
        "https://auth.openai.com.invalid",
        "https://auth.openai.com/?redirect_uri=https://example.test/auth/callback",
        "https://example.test@chatgpt.com",
    ] {
        assert!(login::official(u).is_err())
    }
}
#[test]
fn local_project_recovery_keeps_remote_projects_private() {
    let user = |s: &str| json!({"userId":"workspace","chatgptUserId":s});
    let key = |s: &str| auth::hash(&json!([s, "workspace"]).to_string());
    let state = "electron-account-renderer-state-v1";
    let src = json!({state:{"owner":key("a"),"inactive":{}},"local-projects":{"project":{"id":"project","name":"local","rootPaths":["/tmp/test"]},"remote":{"id":"remote","name":"remote","rootPaths":["/tmp/test"],"hostId":"ssh"}},"project-order":["project","remote"]});
    let next = projects::change(&src.to_string(), &user("a"), &user("b"), &Value::Null)
        .unwrap()
        .unwrap();
    let data: Value = serde_json::from_str(&next).unwrap();
    let target = &data[state]["inactive"][key("b")]["globals"];
    assert_eq!(target["project-order"], json!(["project"]));
    assert!(target["local-projects"]["remote"].is_null());
    let receipt = projects::receipt(&next, &user("b"));
    assert!(projects::change(&src.to_string(), &user("c"), &user("b"), &Value::Null).is_err());
    assert!(projects::change(&next, &user("b"), &user("a"), &receipt)
        .unwrap()
        .is_none());
    assert!(projects::change(&next, &user("c"), &user("b"), &receipt).is_err());
    assert!(projects::change(&format!("{next} "), &user("b"), &user("c"), &receipt).is_err());
    let third = projects::change(&next, &user("b"), &user("c"), &receipt)
        .unwrap()
        .unwrap();
    let after: Value = serde_json::from_str(&third).unwrap();
    assert_eq!(after[state]["owner"], key("a"));
    assert_eq!(
        after[state]["inactive"][key("c")]["globals"]["project-order"],
        json!(["project"])
    );
}
