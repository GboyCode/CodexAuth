//! End-to-end Windows recovery with a simulated desktop and temporary vault.
use super::background::{behind, desktop, enable, failed, retry};
use super::*;

fn quick(seconds: u64) -> (tempfile::TempDir, Core, String, String) {
    let (tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    let source = text(&core.store.index["activeAccountId"]).to_owned();
    core.update_settings(json!({"switchOnExhaustion":true,"resumeOnSwitch":true,
        "autoSwitchCountdownSeconds":seconds}))
        .unwrap();
    behind(&core);
    (tmp, core, source, target)
}

fn finish(core: &mut Core) {
    let details = core.ready_countdown().unwrap();
    assert_eq!(details["quotaFirst"], true);
    assert_eq!(details["seconds"], 5);
    assert!(core.recovery.warning.as_ref().unwrap().target.is_none());
    core.recovery.warning.as_mut().unwrap().deadline = Some(Instant::now());
    core.recover_tick();
}

#[test]
fn confirmed_limit_skips_unrelated_work_and_resumes_one_background_turn() {
    let (_tmp, mut core, _, target) = quick(5);
    desktop(&core).recent.borrow_mut()["threads"][0]["status"] = json!("active");
    let db = rusqlite::Connection::open(core.store.home.join("queue_1.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE queued_items(id); INSERT INTO queued_items VALUES('queued');")
        .unwrap();
    core.recover_tick();
    assert!(core.recovery.counting());
    assert!(desktop(&core).events.borrow().is_empty());
    finish(&mut core);
    assert_eq!(core.store.index["activeAccountId"], target);
    assert_eq!(
        *desktop(&core).events.borrow(),
        ["close", "switched", "start"]
    );
    assert_eq!(core.recovery.journal["pending"]["jobs"], json!([]));
    core.load_recovery().unwrap();
    for _ in 0..4 {
        core.recover_tick();
    }
    assert_eq!(
        *desktop(&core).events.borrow(),
        ["close", "switched", "start", "open:demo", "send:demo"]
    );
    assert_eq!(desktop(&core).sent.borrow().len(), 1);
}

#[test]
fn cannot_read_history_before_switch_and_no_eligible_failure_is_ok() {
    let (_tmp, mut core, _, target) = quick(0);
    desktop(&core).unavailable.set(true);
    core.recover_tick();
    assert!(!core.recovery.counting());
    assert_eq!(core.store.index["activeAccountId"], target);
    desktop(&core).unavailable.set(false);
    desktop(&core).turns.borrow_mut()["demo"] =
        json!({"id":"done","status":"completed","completedAt":ms()/1000-10});
    core.recovery.journal["pending"]["createdAt"] = json!(ms() - 11_000);
    core.recover_tick();
    assert!(core.recovery.journal["pending"].is_null());
    assert_eq!(core.recovery.status["state"], "switched");
    assert!(desktop(&core).sent.borrow().is_empty());
}

#[test]
fn estimated_stale_or_specialized_quota_is_not_exhaustion() {
    let (_tmp, mut core, source, _) = quick(5);
    let later = ms() / 1000 + 1000;
    for q in [
        V::Null,
        json!({"session":{"usedPercent":98,"resetsAt":later}}),
        json!({"weekly":{"usedPercent":100,"resetsAt":0}}),
        json!({"unknownWindow":true,"weekly":{"usedPercent":100,"resetsAt":later}}),
        json!({"additional":[{"allowed":false}]}),
        json!({"allowed":true,"session":{"usedPercent":100,"resetsAt":later}}),
    ] {
        core.recovery.quotas.as_mut().unwrap()[&source] = q;
        retry(&mut core);
        assert!(!core.recovery.counting());
        assert!(desktop(&core).events.borrow().is_empty());
    }
    core.recovery.quotas.as_mut().unwrap()[&source] =
        json!({"weekly":{"usedPercent":100,"resetsAt":later}});
    retry(&mut core);
    assert!(core.recovery.counting());
    core.recovery.quotas.as_mut().unwrap()[&source] = json!({"allowed":true});
    finish(&mut core);
    assert!(
        desktop(&core).events.borrow().is_empty(),
        "quota recovered during countdown"
    );
}

#[test]
fn cancel_survives_restart_until_quota_recovers() {
    let (_tmp, mut core, source, _) = quick(5);
    core.recover_tick();
    assert_eq!(core.ready_countdown().unwrap()["seconds"], 5);
    core.cancel_countdown().unwrap();
    core.load_recovery().unwrap();
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert!(desktop(&core).events.borrow().is_empty());
    for allowed in [true, false] {
        core.recovery.quotas.as_mut().unwrap()[&source] = json!({"allowed":allowed});
        retry(&mut core);
        assert_eq!(core.recovery.counting(), !allowed);
    }
}

#[test]
fn no_backup_keeps_login_and_does_not_repeat_empty_countdowns() {
    let (_tmp, mut core, source, target) = quick(5);
    let saved = core.recovery.quotas.as_ref().unwrap()[&target].clone();
    core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
    core.recover_tick();
    finish(&mut core);
    assert!(core.recovery.retry > ms());
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert_eq!(core.store.index["activeAccountId"], source);
    assert!(desktop(&core).events.borrow().is_empty());
    core.recovery.quotas.as_mut().unwrap()[&target] = saved;
    retry(&mut core);
    finish(&mut core);
    assert_eq!(core.store.index["activeAccountId"], target);
}

#[test]
fn empty_after_restart_skips_to_another_verified_account_without_replaying() {
    let (_tmp, mut core, source, target) = quick(5);
    core.recover_tick();
    finish(&mut core);
    let closed = core.recovery.journal["pending"]["closedAt"].clone();
    let next = add_backup(&mut core, "next", 350);
    core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
    core.recover_tick();
    assert_eq!(core.ready_countdown().unwrap()["fallback"], true);
    finish(&mut core);
    assert_eq!(core.store.index["activeAccountId"], next);
    let pending = &core.recovery.journal["pending"];
    assert_eq!(pending["closedAt"], closed);
    assert!(tried(pending, &source) && tried(pending, &target));
    for _ in 0..4 {
        core.recover_tick();
    }
    assert_eq!(
        *desktop(&core).events.borrow(),
        [
            "close",
            "switched",
            "start",
            "close",
            "switched",
            "start",
            "open:demo",
            "send:demo"
        ]
    );
}

#[test]
fn old_new_and_changed_turns_never_receive_a_prompt() {
    for when in [-5, 120, 2] {
        let (_tmp, mut core, _, _) = quick(0);
        desktop(&core).turns.borrow_mut()["demo"] = failed("old", when);
        core.recover_tick();
        core.recover_tick();
        if when == 2 {
            assert_eq!(core.recovery.journal["pending"]["jobs"][0]["turnId"], "old");
            desktop(&core).turns.borrow_mut()["demo"] = json!({"id":"other","status":"inProgress"});
        }
        core.recover_tick();
        assert!(desktop(&core).sent.borrow().is_empty());
    }
}

#[test]
fn changed_client_or_independent_writer_prevents_restart() {
    for conflict in 0..4 {
        let (_tmp, mut core, source, target) = quick(5);
        core.recover_tick();
        match conflict {
            0 => desktop(&core).conflict.set(true),
            1 => desktop(&core).blocked_stop.set(true),
            2 => {
                core.recovery.quotas.as_mut().unwrap()[&target]["authFingerprint"] =
                    json!("different")
            }
            _ => {
                core.signal.fetch_add(1, Ordering::SeqCst);
            }
        }
        finish(&mut core);
        assert!(desktop(&core).events.borrow().is_empty());
        assert!(core.recovery.journal["pending"].is_null());
        assert_eq!(core.store.index["activeAccountId"], source);
    }
}

#[test]
fn store_restores_preferences_and_zero_without_replaying_old_requests() {
    let (_tmp, mut core, _) = fixture();
    assert_eq!(core.store.setting("autoSwitchCountdownSeconds"), 5);
    assert_eq!(core.store.setting("switchOnExhaustion"), false);
    assert_eq!(core.store.setting("resumeOnSwitch"), false);
    for n in [0, 5, 30, 300] {
        core.update_settings(json!({"autoSwitchOnLimit":true,"switchOnExhaustion":true,
           "resumeOnSwitch":true,"autoSwitchCountdownSeconds":n}))
            .unwrap();
        core.store.index = V::Null;
        core.store.open().unwrap();
        core.load_recovery().unwrap();
        assert!(core.quota_first_enabled());
        assert_eq!(core.store.setting("resumeOnSwitch"), true);
        assert_eq!(core.countdown_seconds(false), n);
        assert_eq!(core.countdown_seconds(true), if n == 0 { 5 } else { n });
        assert!(core.recovery.journal["pending"].is_null());
    }
    core.update_settings(json!({"resumeOnSwitch":false}))
        .unwrap();
    core.store.open().unwrap();
    assert_eq!(core.store.setting("resumeOnSwitch"), false);
    assert_eq!(core.countdown_seconds(false), 300);
}

#[test]
fn independent_cli_suppresses_repeat_alerts_until_the_conflict_clears() {
    let (_tmp, mut core, _, target) = quick(5);
    desktop(&core).conflict.set(true);
    core.recover_tick();
    finish(&mut core);
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert!(desktop(&core).events.borrow().is_empty());
    desktop(&core).conflict.set(false);
    retry(&mut core);
    finish(&mut core);
    assert_eq!(core.store.index["activeAccountId"], target);
}

#[test]
fn disable_cancels_immediately_and_a_long_countdown_is_honored() {
    let (_tmp, mut core, source, _) = quick(300);
    core.recover_tick();
    assert_eq!(core.ready_countdown().unwrap()["seconds"], 300);
    core.recover_tick();
    assert!(core.recovery.counting());
    core.update_settings(json!({"switchOnExhaustion":false}))
        .unwrap();
    assert!(!core.recovery.counting());
    assert_eq!(core.store.index["activeAccountId"], source);
    assert!(desktop(&core).events.borrow().is_empty());
}

#[test]
fn confirmed_exhaustion_survives_an_old_reauth_marker_on_the_current_row() {
    let (_tmp, mut core, _, target) = quick(0);
    core.store
        .edit(|idx| {
            idx["accounts"][0]["needsReauth"] = json!(true);
            Ok(())
        })
        .unwrap();
    core.recover_tick();
    assert_eq!(core.store.index["activeAccountId"], target);
}
