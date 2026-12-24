//! No live processes, credentials or messages. The desktop transport records
//! calls while the scheduler, DB, encrypted account store and switch are real.
use super::*;

fn client(core: &Core) -> &SimulatedDesktop {
    core.recovery.desktop.as_ref().unwrap()
}

fn auto(core: &mut Core, target: &str) {
    let source = text(&core.store.index["activeAccountId"]).to_owned();
    core.store
        .edit(|idx| {
            idx["settings"]["autoSwitchOnLimit"] = json!(true);
            idx["settings"]["autoSwitchEnabledAt"] = json!(ms() - 90_000);
            // Automatic recovery must restart even if ordinary manual switches do not.
            idx["settings"]["restartAfterSwitch"] = json!(false);
            Ok(())
        })
        .unwrap();
    let quotas = core.recovery.quotas.as_mut().unwrap();
    quotas[&source] = json!({"limitReached":true});
    quotas[target]["authFingerprint"] = json!(hash(&auth("standby")));
}

fn local(id: &str) -> V {
    json!({"id":id,"kind":"codex","hostId":"local","status":"idle"})
}

fn retry(core: &mut Core) {
    core.recovery.retry = 0;
    core.recover_tick();
}

#[test]
fn closes_switches_restarts_and_opens_only_the_first_recent_thread() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    // Neither the SQL anchor ("demo"), nor a sorted ID, nor a pin is Recent #1.
    *client(&core).recent.borrow_mut() = json!({
        "threads":[local("a-pin"),{"kind":"chatgpt","id":"chat"},
            {"kind":"codex","id":"remote","hostId":"other"},local("z-recent"),local("demo")],
        "pinnedThreads":[local("a-pin")]
    });
    core.recover_tick();
    assert_eq!(
        core.recovery.warning.as_ref().unwrap().batch[0]["threadId"],
        "z-recent"
    );
    expire(&mut core, &target);
    assert_eq!(core.store.current().unwrap().raw, auth("standby"));
    assert!(client(&core).running.get());
    assert_eq!(
        *client(&core).events.borrow(),
        ["close", "switched", "start"]
    );

    *client(&core).recent.borrow_mut() = json!({"threads":[local("demo"),local("z-recent")]});
    core.recover_tick();
    core.recover_tick();
    assert_eq!(
        *client(&core).events.borrow(),
        [
            "close",
            "switched",
            "start",
            "open:z-recent",
            "send:z-recent"
        ]
    );
    let sent = client(&core).sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["hostId"], "local");
    assert_eq!(sent[0]["prompt"], jobs::prompt(&V::Null));
}

#[test]
fn a_completed_cancelled_or_unrelated_first_thread_never_selects_an_older_failure() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    *client(&core).recent.borrow_mut() = json!({"threads":[local("z-recent"),local("demo")]});
    for status in ["completed", "interrupted", "failed"] {
        *client(&core).turns.borrow_mut() = json!({"z-recent":{"id":"latest","status":status,
            "completedAt":ms()/1000,"error":{"codexErrorInfo":"other"}}});
        retry(&mut core);
        assert!(!core.recovery.counting());
    }
    *client(&core).recent.borrow_mut() = json!({"threads":[],"pinnedThreads":[local("demo")]});
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert!(client(&core).events.borrow().is_empty());
}

#[test]
fn reordering_keeps_the_original_target_but_an_active_pin_blocks_restart() {
    for pin_busy in [true, false] {
        let (_tmp, mut core, target) = fixture();
        auto(&mut core, &target);
        core.recover_tick();
        *client(&core).recent.borrow_mut() = if pin_busy {
            json!({"threads":[local("demo")],"pinnedThreads":[{"id":"pin","kind":"codex","hostId":"local","status":"active"}]})
        } else {
            json!({"threads":[local("new-first"),local("demo")]})
        };
        expire(&mut core, &target);
        if pin_busy {
            assert_eq!(core.store.current().unwrap().raw, auth("origin"));
            assert!(client(&core).events.borrow().is_empty());
        } else {
            core.recover_tick();
            assert_eq!(client(&core).sent.borrow()[0]["threadId"], "demo");
        }
    }
}

#[test]
fn unlisted_live_work_is_checked_before_a_restart() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    *client(&core).recent.borrow_mut() = json!({"threads":[local("recent")]});
    *client(&core).history.borrow_mut() = json!({"threads":[{"id":"demo","kind":"codex","hostId":"local","status":{"type":"active"}}]});
    core.recover_tick();
    assert!(!core.recovery.counting());
    assert!(client(&core).events.borrow().is_empty());
    *client(&core).history.borrow_mut() = json!({"threads":[local("demo")]});
    retry(&mut core);
    assert!(core.recovery.counting());
}

#[test]
fn an_external_writer_does_not_consume_the_failure_or_leave_a_switch_marker() {
    for point in ["before", "during", "last-moment"] {
        let (_tmp, mut core, target) = fixture();
        auto(&mut core, &target);
        client(&core).conflict.set(point == "before");
        core.recover_tick();
        if point != "before" {
            client(&core).conflict.set(point == "during");
            client(&core).blocked_stop.set(point == "last-moment");
            expire(&mut core, &target);
        }
        assert_eq!(
            core.recovery.status(true)["message"],
            crate::win_client::EXTERNAL
        );
        assert!(client(&core).events.borrow().is_empty());
        assert_eq!(core.recovery.journal["handled"], json!([]));
        assert!(core.recovery.journal["pending"].is_null());
        assert_eq!(core.store.current().unwrap().raw, auth("origin"));
        client(&core).conflict.set(false);
        client(&core).blocked_stop.set(false);
        retry(&mut core);
        expire(&mut core, &target);
        core.recover_tick();
        assert_eq!(client(&core).sent.borrow().len(), 1);
    }
}

#[test]
fn a_slow_restart_or_delayed_thread_load_never_duplicates_a_prompt_or_launch() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    core.recover_tick();
    expire(&mut core, &target);
    client(&core).unavailable.set(true);
    retry(&mut core);
    assert_eq!(
        *client(&core).events.borrow(),
        ["close", "switched", "start"]
    );
    client(&core).unavailable.set(false);
    client(&core).missing_after_open.set(true);
    retry(&mut core);
    assert!(client(&core).sent.borrow().is_empty());
    client(&core).unavailable.set(false);
    retry(&mut core);
    retry(&mut core);
    assert_eq!(
        *client(&core).events.borrow(),
        ["close", "switched", "start", "open:demo", "send:demo"]
    );
}

#[test]
fn launch_is_retried_once_and_manual_start_can_finish_the_pending_job() {
    for fail_again in [false, true] {
        let (_tmp, mut core, target) = fixture();
        auto(&mut core, &target);
        client(&core).failed_start.set(true);
        core.recover_tick();
        expire(&mut core, &target);
        assert_eq!(core.recovery.status(true)["message"], START_AGAIN);
        assert_eq!(core.store.current().unwrap().raw, auth("standby"));
        client(&core).failed_start.set(fail_again);
        retry(&mut core);
        if fail_again {
            retry(&mut core);
            assert_eq!(core.recovery.status(true)["message"], OPEN_CLIENT);
            client(&core).running.set(true);
        }
        assert_eq!(
            *client(&core).events.borrow(),
            ["close", "switched", "start", "start"]
        );
        retry(&mut core);
        assert_eq!(client(&core).sent.borrow().len(), 1);
    }
}

#[test]
fn long_running_continuation_is_acknowledged_without_waiting_for_completion() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    core.recover_tick();
    expire(&mut core, &target);
    core.recover_tick();
    *client(&core).turn.borrow_mut() = json!({"id":"new","status":"inProgress","startedAt":ms()/1000,
        "items":[{"type":"userMessage","content":[{"type":"text","text":jobs::prompt(&V::Null)}]}]});
    core.recover_tick();
    assert_eq!(core.recovery.status(true)["state"], "resuming");
    core.recovery.journal["pending"]["jobs"][0]["sentAt"] = json!(ms() - 20000);
    core.recover_tick();
    core.recover_tick();
    assert_eq!(core.recovery.status(true)["state"], "resumed");
    assert_eq!(client(&core).sent.borrow().len(), 1);
}

#[test]
fn unknown_delivery_is_never_repeated() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    core.recover_tick();
    expire(&mut core, &target);
    client(&core).lost_ack.set(true);
    core.recover_tick();
    assert_eq!(
        core.recovery.journal["pending"]["jobs"][0]["phase"],
        "sending"
    );
    core.recovery.journal["pending"]["jobs"][0]["sentAt"] = json!(ms() - 61000);
    retry(&mut core);
    retry(&mut core);
    assert_eq!(core.recovery.status(true)["state"], "attention");
    assert_eq!(client(&core).sent.borrow().len(), 1);
}

#[test]
fn a_reordered_recent_list_cannot_redirect_multi_account_recovery() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    core.store
        .edit(|idx| {
            idx["accounts"][0]["quotaSnapshot"] =
                json!({"session":{"usedPercent":3,"resetsAt":ms()/1000+90}});
            Ok(())
        })
        .unwrap();
    let third = add_backup(&mut core, "third", 600);
    core.recover_tick();
    expire(&mut core, &target);
    core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
    *client(&core).recent.borrow_mut() = json!({"threads":[local("different"),local("demo")]});
    core.recover_tick();
    expire(&mut core, &third);
    core.recover_tick();
    assert_eq!(
        *client(&core).events.borrow(),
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
    assert_eq!(core.store.current().unwrap().raw, auth("third"));
}

#[test]
fn a_recent_sign_in_failure_is_resumed_with_the_sign_in_prompt() {
    let (_tmp, mut core, target) = fixture();
    auto(&mut core, &target);
    *client(&core).turn.borrow_mut() = json!({"id":"expired","status":"failed","completedAt":ms()/1000,
        "error":{"codexErrorInfo":"unauthorized","message":"Your access token could not be refreshed because your refresh token has expired."}});
    core.recover_tick();
    expire(&mut core, &target);
    core.recover_tick();
    let sent = client(&core).sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["prompt"],
        jobs::prompt(&json!({"authRevoked":true}))
    );
}
