// Exercise the real scheduler, CLI boundary and result handler with a private
// temporary vault and a synthetic CLI. Never use the developer's real login.
use super::*;
use crate::engine::{Event, Profile};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{atomic::AtomicU64, mpsc, Arc},
};

struct Fixture {
    core: Core,
    events: mpsc::Receiver<Event>,
    root: PathBuf,
    id: String,
    cipher: Vault,
    initial: cred::NativeCredential,
    _tmp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cipher = Vault::from_secret(b"test-only-usage-cipher").unwrap();
        let (tx, events) = mpsc::channel();
        let mut core = Core::new(
            None,
            Profile {
                app_data: tmp.path().join("app"),
                home: tmp.path().join("home"),
                isolated: false,
                verify: false,
                vault: Some(cipher.clone()),
            },
            tx,
            Arc::new(AtomicU64::new(0)),
        );
        let root = core.gravity_root().unwrap();
        assert!(root.starts_with(tmp.path()));
        let initial = cred::parse_native_credential(r#"{"access_token":"test-old","refresh_token":"test-refresh","id_token_email":"test@example.com"}"#).unwrap();
        let mut accounts = vault::AccountVault::default();
        let (id, _) =
            vault::upsert_account(&mut accounts, &cipher, &initial, None, None, None, true)
                .unwrap();
        vault::save(&root, &accounts).unwrap();
        core.remember_gravity_login(&accounts, Some(&initial), None);
        core.gravity_auto.watch_root_started = true;
        core.gravity_auto.watch_conv_started = true;
        core.gravity_auto.next_refresh = 0;
        core.gravity_auto.next_backup_scan = 0;
        core.store.index["settings"]["autoSwitchOnLimit"] = json!(true);
        let exe = tmp.path().join("mock-agy");
        fs::write(&exe, r#"#!/bin/sh
set -eu
test "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1
test "$HOME" = "$USERPROFILE"
test "$HOME" -ef .
test "$*" = "usage --output-format json"
file=.gemini/antigravity-cli/antigravity-oauth-token
case "$(cat "$file")" in
  *test-old*) printf '%s' '{"access_token":"test-new","refresh_token":"test-next","id_token_email":"test@example.com"}' > "$file";;
  *test-new*) ;;
  *) exit 1;;
esac
printf '%s' '{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.71}]}]}}}'
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        core.gravity_cli = Some(cli::CliInfo {
            installed: true,
            supports_usage: true,
            supports_silent_usage: true,
            path: Some(exe.to_string_lossy().into_owned()),
            ..Default::default()
        });
        Self {
            core,
            events,
            root,
            id,
            cipher,
            initial,
            _tmp: tmp,
        }
    }

    fn finish(&mut self) {
        assert!(self.core.gravity_usage_job.is_some());
        let Event::Gravity(event) = self.events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("missing usage event")
        };
        self.core.on_gravity_event(*event);
        assert!(self.core.gravity_usage_job.is_none());
        assert!(!fs::read_dir(&self.root).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("usage-probe-")));
    }
}

#[test]
fn external_switch_logout_and_denied_read_keep_identities_separate() {
    let mut f = Fixture::new();
    let mut accounts = vault::load(&f.root).unwrap();
    let other = cred::parse_native_credential(r#"{"access_token":"other","refresh_token":"different","id_token_email":"other@example.com"}"#).unwrap();
    let (id, _) =
        vault::upsert_account(&mut accounts, &f.cipher, &other, None, None, None, false).unwrap();
    vault::save(&f.root, &accounts).unwrap();
    f.core.gravity_auto.pending_refresh = Some(f.id.clone());
    f.core
        .apply_gravity_login(&f.root, &mut accounts, false, Ok(Some(other)))
        .unwrap();
    assert_eq!(f.core.gravity_auto.active_id(), Some(id.as_str()));
    assert!(f.core.gravity_auto.pending_refresh.is_none());
    assert!(f.core.gravity_auto.next_refresh <= ms());
    f.core
        .apply_gravity_login(&f.root, &mut accounts, false, Err("locked".into()))
        .unwrap();
    assert_eq!(f.core.gravity_auto.active_id(), Some(id.as_str()));
    f.core
        .apply_gravity_login(&f.root, &mut accounts, false, Ok(None))
        .unwrap();
    assert!(f.core.gravity_auto.active_id().is_none());
    assert_eq!(vault::load(&f.root).unwrap().accounts.len(), 2);
}

#[test]
fn scheduled_and_manual_current_usage_are_isolated_and_preserve_rotation() {
    let mut f = Fixture::new();
    f.core.gravity_tick(0);
    f.finish();
    let mut accounts = vault::load(&f.root).unwrap();
    let row = &mut accounts.accounts[0];
    assert_eq!(
        row.usage.as_ref().unwrap().buckets[0].remaining_percent,
        71.
    );
    assert_eq!(
        row.native_baseline.as_deref(),
        Some(f.initial.content_hash.as_str())
    );
    assert!(!vault::sync_credential(row, &f.cipher, &f.initial));
    // Desktop refreshed only its access token, retaining the superseded refresh token.
    let desktop =
        cred::parse_native_credential(&f.initial.contents.replace("test-old", "desktop-new"))
            .unwrap();
    assert!(!vault::sync_credential(row, &f.cipher, &desktop));
    vault::upsert_account(&mut accounts, &f.cipher, &desktop, None, None, None, true).unwrap();
    assert_eq!(
        vault::decrypt_credentials(&accounts.accounts[0], &f.cipher)
            .unwrap()
            .access_token
            .as_str(),
        "test-new"
    );
    assert!(!fs::read_to_string(f.root.join("vault.json"))
        .unwrap()
        .contains("test-new"));
    // The standby scan and UI repaint must not read back the native credential.
    f.core.gravity_tick(0);
    assert!(f.core.gravity_usage_job.is_none());
    f.core.store.index["settings"]["lastProvider"] = json!("gravity");
    let tray = f.core.tray_data();
    assert_eq!(tray["gravity"][0]["isActive"], true);
    assert_eq!(tray["provider"], "gravity");
    assert_eq!(tray["status"]["quota"]["session"]["usedPercent"], 29.);
    assert!(tray["status"]["quota"]["weekly"].is_null());
    assert!(!tray.to_string().contains("test-new"));
    f.core.store.index["settings"]["trayQuotaMode"] = json!("codex");
    assert!(f.core.tray_data()["status"]["quota"].is_null());
    assert!(f.core.gravity_usage_job.is_none());
    let view = f.core.build_gravity_auth_state(false, false).unwrap();
    assert_eq!(view["activeAccountId"], f.id);
    assert!(!view.to_string().contains("test-new"));
    for args in [json!([]), json!([f.id])] {
        let (tx, rx) = tokio::sync::oneshot::channel();
        f.core.gravity_usage_async(&args, Some(tx));
        f.finish();
        assert_eq!(rx.blocking_recv().unwrap().unwrap()["accountId"], f.id);
    }
}

#[test]
fn locked_or_failed_probe_keeps_quota_without_native_fallback() {
    let mut f = Fixture::new();
    f.core.gravity_tick(0);
    f.finish();
    let old = vault::load(&f.root).unwrap();
    f.core.gravity_cli.as_mut().unwrap().path = Some("/usr/bin/false".into());
    f.core.gravity_auto.next_refresh = 0;
    f.core.gravity_tick(0);
    f.finish();
    assert!(f.core.gravity_auto.backoff_until > ms());
    let failed = vault::load(&f.root).unwrap();
    assert_eq!(old.accounts[0].usage, failed.accounts[0].usage);
    assert_eq!(
        old.accounts[0].credentials_enc,
        failed.accounts[0].credentials_enc
    );
    assert_eq!(
        failed.accounts[0].usage_error,
        Some(vault::UsageError::Stale)
    );
    let prior = fs::read(f.root.join("vault.json")).unwrap();
    f.core.gravity_auto.reset_backoff();
    f.core.gravity_auto.next_refresh = 0;
    f.core.store.profile.vault = None;
    f.core.gravity_tick(0);
    assert!(f.core.gravity_usage_job.is_none());
    assert!(f.core.gravity_auto.backoff_until > ms());
    assert!(f.core.store.profile.vault.is_none());
    assert_eq!(fs::read(f.root.join("vault.json")).unwrap(), prior);
}

#[test]
fn generic_sign_in_prompt_keeps_cache_and_retries_after_backoff() {
    let mut f = Fixture::new();
    f.core.gravity_tick(0);
    f.finish();
    let before = vault::load(&f.root).unwrap();
    let exe = f.core.gravity_cli.as_ref().unwrap().path.clone().unwrap();
    let script = fs::read_to_string(&exe).unwrap();
    fs::write(
        &exe,
        "#!/bin/sh\necho 'Error: Please sign in to view account usage.' >&2\nexit 1\n",
    )
    .unwrap();
    f.core.gravity_auto.next_refresh = 0;
    f.core.gravity_tick(0);
    f.finish();

    let failed = vault::load(&f.root).unwrap();
    let row = &failed.accounts[0];
    assert_eq!(row.usage, before.accounts[0].usage);
    assert_eq!(row.credentials_enc, before.accounts[0].credentials_enc);
    assert_eq!(vault::account_view(row, None)["usageError"], "stale");
    assert_eq!(f.core.gravity_menu().unwrap()["issue"], "stale");
    assert!(!auto::verified_candidate(row, ms(), 60_000));
    assert!(f.core.gravity_auto.backoff_until > ms());
    f.core.gravity_tick(0);
    assert!(f.core.gravity_usage_job.is_none());

    fs::write(&exe, script).unwrap();
    f.core.gravity_auto.backoff_until = 0;
    f.core.gravity_auto.next_refresh = 0;
    f.core.gravity_tick(0);
    f.finish();
    assert!(f.core.gravity_menu().unwrap()["issue"].is_null());
    assert_eq!(f.core.gravity_auto.fail_streak, 0);
}

#[test]
fn old_unconfirmed_reauth_is_rechecked_without_relogin() {
    let mut f = Fixture::new();
    let path = f.root.join("vault.json");
    let mut legacy: V = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    legacy["accounts"][0]["usageError"] = json!("reauth");
    fs::write(&path, legacy.to_string()).unwrap();
    assert_eq!(f.core.gravity_menu().unwrap()["issue"], "stale");
    f.core.gravity_tick(0);
    f.finish();
    let accounts = vault::load(&f.root).unwrap();
    assert!(accounts.accounts[0].usage_error.is_none());
    assert!(accounts.accounts[0].usage.is_some());
}

#[test]
fn manual_network_failure_cannot_clear_a_confirmed_grant_rejection() {
    let mut f = Fixture::new();
    let mut accounts = vault::load(&f.root).unwrap();
    accounts.accounts[0].usage_error = Some(vault::UsageError::InvalidGrant);
    vault::save(&f.root, &accounts).unwrap();
    let exe = f.core.gravity_cli.as_ref().unwrap().path.clone().unwrap();
    let script = fs::read_to_string(&exe).unwrap();
    fs::write(&exe, "#!/bin/sh\necho 'connection reset' >&2\nexit 1\n").unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    f.core.gravity_usage_async(&json!([f.id]), Some(tx));
    f.finish();
    assert!(rx.blocking_recv().unwrap().is_err());
    assert_eq!(f.core.gravity_menu().unwrap()["issue"], "reauth");

    fs::write(&exe, script).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    f.core.gravity_usage_async(&json!([f.id]), Some(tx));
    f.finish();
    assert!(rx.blocking_recv().unwrap().is_ok());
    assert!(f.core.gravity_menu().unwrap()["issue"].is_null());
}

#[test]
fn failed_usage_still_commits_a_verified_rotation() {
    let mut f = Fixture::new();
    let exe = f.core.gravity_cli.as_ref().unwrap().path.as_ref().unwrap();
    let script = fs::read_to_string(exe).unwrap();
    fs::write(
        exe,
        script.replace("esac", "esac\necho invalid_grant >&2\nexit 1"),
    )
    .unwrap();
    f.core.gravity_tick(0);
    f.finish();
    let accounts = vault::load(&f.root).unwrap();
    let row = &accounts.accounts[0];
    assert!(row.usage.is_none());
    assert_eq!(row.usage_error, Some(vault::UsageError::InvalidGrant));
    assert_eq!(vault::account_view(row, None)["usageError"], "reauth");
    assert_eq!(f.core.gravity_menu().unwrap()["issue"], "reauth");
    assert_eq!(
        vault::decrypt_credentials(row, &f.cipher)
            .unwrap()
            .access_token
            .as_str(),
        "test-new"
    );
    assert!(auto::select_candidate(
        &accounts.accounts,
        &auto::Verification::new("another"),
        ms()
    )
    .is_none());
    f.core.gravity_auto.reset_backoff();
    f.core.gravity_auto.next_refresh = 0;
    f.core.gravity_tick(0);
    assert!(
        f.core.gravity_usage_job.is_none(),
        "a revoked credential needs manual reauthentication"
    );
}

#[test]
fn stale_or_mismatched_quota_cannot_replace_an_account() {
    let mut f = Fixture::new();
    let prior = fs::read(f.root.join("vault.json")).unwrap();
    let result = cli::IsolatedUsageResult {
        usage: Ok(vault::UsageSnapshot {
            checked_at: ms(),
            buckets: vec![],
            summary: None,
        }),
        updated_raw: Some(zeroize::Zeroizing::new(
            f.initial
                .contents
                .replace("test@example.com", "another@example.com"),
        )),
    };
    assert!(f
        .core
        .record_gravity_usage(Some(&f.id), &f.initial.content_hash, true, &result)
        .is_err());
    assert!(f
        .core
        .record_gravity_usage(Some(&f.id), "obsolete", true, &result)
        .is_err());
    f.core.gravity_auto.current = None;
    assert!(f
        .core
        .record_gravity_usage(Some(&f.id), &f.initial.content_hash, true, &result)
        .is_err());
    assert_eq!(fs::read(f.root.join("vault.json")).unwrap(), prior);
}

#[test]
fn changed_active_account_preserves_only_the_verified_rotation() {
    let mut f = Fixture::new();
    f.core.gravity_tick(0);
    f.core.gravity_auto.current = None;
    f.finish();
    let accounts = vault::load(&f.root).unwrap();
    let row = &accounts.accounts[0];
    assert!(row.usage.is_none());
    assert_eq!(
        vault::decrypt_credentials(row, &f.cipher)
            .unwrap()
            .access_token
            .as_str(),
        "test-new"
    );
    assert_eq!(f.core.gravity_auto.backoff_until, 0);
}

#[test]
fn shutdown_cancels_a_stalled_probe_and_preserves_its_rotation() {
    let mut f = Fixture::new();
    let exe = f.core.gravity_cli.as_ref().unwrap().path.as_ref().unwrap();
    let script = fs::read_to_string(exe).unwrap();
    fs::write(exe, format!("{script}\ntouch ../started\nexec sleep 30\n")).unwrap();
    f.core.gravity_tick(0);
    let start = Instant::now();
    while !f.root.join("started").exists() && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(20));
    }
    let stopping = Instant::now();
    f.core.stop_gravity_workers();
    assert!(f.root.join("started").is_file());
    assert!(stopping.elapsed() < Duration::from_secs(5));
    assert!(f.core.gravity_usage_job.is_none());
    assert!(!fs::read_dir(&f.root)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("usage-probe-")));
    let accounts = vault::load(&f.root).unwrap();
    let row = &accounts.accounts[0];
    assert!(row.usage.is_none() && row.usage_error.is_none());
    assert_eq!(
        vault::decrypt_credentials(row, &f.cipher)
            .unwrap()
            .access_token
            .as_str(),
        "test-new"
    );
}

#[test]
fn standby_plan_jobs_are_isolated_serialized_and_leave_selection_unchanged() {
    let mut f = Fixture::new();
    let mut data = vault::load(&f.root).unwrap();
    for name in ["one", "three"] {
        let raw = json!({"access_token":name,"refresh_token":format!("secret-{name}"),
            "id_token_email":format!("{name}@example.test"),"expiry":"2099-01-01T00:00:00Z"});
        let login = cred::parse_native_credential(&raw.to_string()).unwrap();
        vault::upsert_account(&mut data, &f.cipher, &login, None, None, None, false).unwrap();
        f.core
            .gravity_plans
            .queue(data.accounts.last().unwrap(), ms());
    }
    vault::save(&f.root, &data).unwrap();
    let info = f.core.gravity_cli.as_mut().unwrap();
    // The queue must survive a delayed CLI discovery.
    info.version = None;
    f.core.tick_plans();
    let info = f.core.gravity_cli.as_mut().unwrap();
    info.version = Some("1.5.22".into());
    fs::write(
        info.path.as_ref().unwrap(),
        r#"#!/bin/sh
set -eu
test -t 0
test "$1" = "--settings"
test "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1
test "$HOME" -ef .
test "$HOME" = "$USERPROFILE"
test -n "$CAPYSWITCH_EXPECTED_IDENTITY"
test -x "$CAPYSWITCH_STATUS_EXE"
case "$2" in *--capyswitch-plan-status*) ;; *) exit 1;; esac
case "$(cat .gemini/antigravity-cli/antigravity-oauth-token)" in
 *secret*) exit 1;;
 *renewed*) echo Pro > .capyswitch-plan;;
 *one@example.test*) echo Free > .capyswitch-plan;;
 *three@example.test*) echo Ultra > .capyswitch-plan; exit 0;;
 *) exit 1;;
esac
sleep 5
"#,
    )
    .unwrap();
    f.core.tick_plans();
    // A quota read can rotate the saved credential while the CLI is running.
    // Without a subject, discard this result and probe the new session promptly.
    let rotated = cred::parse_native_credential(
        &json!({
            "access_token":"renewed", "refresh_token":"new-secret",
            "expiry":"2099-01-01T00:00:00Z", "id_token_email":"one@example.test"
        })
        .to_string(),
    )
    .unwrap();
    assert!(vault::sync_credential(
        &mut data.accounts[1],
        &f.cipher,
        &rotated
    ));
    vault::save(&f.root, &data).unwrap();
    for _ in 0..100 {
        f.core.tick_plans();
        if vault::load(&f.root).unwrap().accounts[1..]
            .iter()
            .all(|r| r.tier.is_some())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f.core.stop_gravity_workers();
    let result = vault::load(&f.root).unwrap();
    assert_eq!(result.selected_account_id, data.selected_account_id);
    assert_eq!(f.core.gravity_auto.active_id(), Some(f.id.as_str()));
    assert!(result.accounts[0].tier.is_none());
    assert_eq!(result.accounts[1].tier.as_deref(), Some("Google AI Pro"));
    assert_eq!(result.accounts[2].tier.as_deref(), Some("Google AI Ultra"));
    for (a, b) in result.accounts.iter().zip(&data.accounts) {
        assert_eq!(a.credentials_enc, b.credentials_enc);
    }
    assert!(!fs::read_dir(&f.root).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with("usage-probe-")));
}
