use super::*;
use engine::{Engine, Event, Profile};
use serde_json::{json, Value};
fn fixture() -> (tempfile::TempDir, Engine) {
    let root = tempfile::tempdir().unwrap();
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
fn startup() {
    let (_root, e) = fixture();
    call(&e, "start", json!([]));
    let state = call(&e, "state:get", json!([false]));
    assert_eq!(state["accounts"], json!([]));
    assert_eq!(state["version"], "0.2.0");
    call(&e, "shutdown", json!([]));
    e.0.send(Event::Stop).unwrap();
}

use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};
fn auth(name: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let token=format!("fake.{}.test",URL_SAFE_NO_PAD.encode(json!({"sub":name,"email":format!("{name}@example.test"),"https://api.openai.com/auth":{"chatgpt_account_id":"test-workspace","chatgpt_plan_type":"plus"}}).to_string()));
    json!({"auth_mode":"chatgpt","tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-only"}}).to_string()
}
#[test]
fn store_compatibility() {
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let store = root.path().join("app/codex-auth-switcher");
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
    let deleted = call(&e, "account:delete", json!([ids[0]]));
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
    let tool = "../scripts/tauri-compat.cjs";
    let output = Command::new("node")
        .args([tool, "create"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let pass = "fictional-test-password";
    let payload = crypto::portable(false, &data["portable"], pass).unwrap();
    assert_eq!(payload["displayName"], "演示 🧪");
    assert!(crypto::portable(false, &data["portable"], "incorrect-password").is_err());
    let portable = crypto::portable(true, &payload, pass).unwrap();
    let legacy = {
        #[cfg(target_os = "macos")]
        {
            let vault = crypto::Vault::from_secret(b"isolated-test-secret").unwrap();
            assert_eq!(
                vault.unprotect(data["legacy"].as_str().unwrap()).unwrap(),
                "synthetic credential"
            );
            vault.protect("synthetic credential").unwrap()
        }
        #[cfg(windows)]
        {
            let vault = crypto::Vault::open(true).unwrap();
            assert_eq!(
                vault.unprotect(data["legacy"].as_str().unwrap()).unwrap(),
                "synthetic credential"
            );
            vault.protect("synthetic credential").unwrap()
        }
    };
    let mut child = Command::new("node")
        .arg(tool)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"portable":portable,"legacy":legacy})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    assert!(child.wait().unwrap().success());
}
#[test]
fn interrupted_switch() {
    use sha2::{Digest, Sha256};
    let (root, e) = fixture();
    call(&e, "start", json!([]));
    let home = root.path().join("home");
    let store = root.path().join("app/codex-auth-switcher");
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
    use crate::data::Data;
    let dir = tempfile::tempdir().unwrap();
    let mut d = Data::default();
    let path = dir.path().join("sample.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE quotas(id INTEGER, label TEXT); INSERT INTO quotas VALUES(42,'demo')",
        )
        .unwrap();
    let db = d.call("dbOpen", &json!([path])).unwrap();
    let rows = d
        .call(
            "dbQuery",
            &json!([db, "SELECT label FROM quotas WHERE id=?", [42]]),
        )
        .unwrap();
    assert_eq!(rows, json!([{"label":"demo"}]));
    assert!(d
        .call("dbExec", &json!([db, "DELETE FROM quotas"]))
        .is_err());
    d.call("dbClose", &json!([db])).unwrap();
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
        let rows = crate::data::rollout(&path).unwrap();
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
    let store = root.path().join("app/codex-auth-switcher");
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
