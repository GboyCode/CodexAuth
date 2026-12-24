//! Regressions for background interruptions and live quota selection.
use super::*;

pub(super) fn desktop(core: &Core) -> &SimulatedDesktop {
    core.recovery.desktop.as_ref().unwrap()
}

fn local(id: &str) -> V {
    json!({"kind":"codex","id":id,"hostId":"local","status":"idle","updatedAt":ms()/1000})
}

pub(super) fn failed(id: &str, seconds_ago: i64) -> V {
    json!({"id":id,"status":"failed","completedAt":ms()/1000-seconds_ago,
        "error":{"message":"You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at 8:00 PM."}})
}

pub(super) fn enable(core: &mut Core, target: &str, active_first: bool) {
    let source = text(&core.store.index["activeAccountId"]).to_string();
    core.store
        .edit(|index| {
            index["settings"]["autoSwitchOnLimit"] = json!(true);
            index["settings"]["autoSwitchEnabledAt"] = json!(ms() - 90000);
            if active_first {
                index["accounts"].as_array_mut().unwrap().swap(0, 1);
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(core.store.pos(&source).unwrap(), usize::from(!active_first));
    let q = core.recovery.quotas.as_mut().unwrap();
    q[&source] = json!({"allowed":false,"session":{"usedPercent":100,"resetsAt":ms()/1000+1800}});
    q[target]["authFingerprint"] = json!(hash(&auth("standby")));
}

pub(super) fn behind(core: &Core) {
    *desktop(core).recent.borrow_mut() = json!({"threads":[local("front"),local("demo")]});
    *desktop(core).turns.borrow_mut() = json!({
        "front":{"id":"finished","status":"completed","completedAt":ms()/1000-30},
        "demo":failed("background",2)
    });
}

pub(super) fn retry(core: &mut Core) {
    core.recovery.retry = 0;
    core.recover_tick();
}

#[test]
fn background_limit_switches_from_row_zero_and_never_sends_to_the_foreground() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    behind(&core);
    core.recover_tick();
    assert!(
        core.recovery.counting(),
        "a completed foreground task must not hide the quota failure"
    );
    let w = core.recovery.warning.as_ref().unwrap();
    assert_eq!(w.batch[0]["turnId"], "background");
    expire(&mut core, &target);
    core.recover_tick();
    core.recover_tick();
    assert_eq!(
        *desktop(&core).events.borrow(),
        ["close", "switched", "start", "open:demo", "send:demo"]
    );
    assert_eq!(core.store.current().unwrap().raw, auth("standby"));
}

#[test]
fn live_foreground_delays_background_switch_without_forgetting_it() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    behind(&core);
    desktop(&core).recent.borrow_mut()["threads"][0]["status"] = json!("active");
    core.recover_tick();
    assert!(!core.recovery.counting());
    assert_eq!(core.recovery.journal["handled"], json!([]));
    assert!(desktop(&core).events.borrow().is_empty());
    desktop(&core).recent.borrow_mut()["threads"][0]["status"] = json!("idle");
    retry(&mut core);
    expire(&mut core, &target);
    core.recover_tick();
    assert_eq!(desktop(&core).sent.borrow()[0]["threadId"], "demo");
}

#[test]
fn the_first_row_can_be_a_target_even_if_an_old_snapshot_says_empty() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, false);
    core.store.edit(|idx|{
        idx["accounts"][0]["quotaSnapshot"]=json!({"session":{"usedPercent":100,"resetsAt":ms()/1000+7200},"checkedAt":iso(ms()-3600000),"limitReached":true});
        Ok(())
    }).unwrap();
    core.recovery.journal["excluded"][&target] =
        json!({"confirmedAt":ms()-3600000,"retryAt":ms()+7200000});
    core.recover_tick();
    expire(&mut core, &target);
    assert_eq!(core.store.current().unwrap().raw, auth("standby"));
}

#[test]
fn an_unverifiable_candidate_at_expiry_yields_to_the_next_verified_row() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    let first = add_backup(&mut core, "first", 200);
    let other = add_backup(&mut core, "other", 800);
    core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
    core.recover_tick();
    core.recovery.quotas.as_mut().unwrap()[&first] =
        json!({"unknownWindow":true,"authFingerprint":hash(&auth("first"))});
    expire(&mut core, &first);
    assert!(desktop(&core).events.borrow().is_empty());
    core.recovery.quotas.as_mut().unwrap()[&first] = json!({"session":{"usedPercent":1,"resetsAt":ms()/1000+120},"authFingerprint":hash(&auth("first"))});
    core.recover_tick();
    expire(&mut core, &other);
    core.recover_tick();
    assert_eq!(core.store.current().unwrap().raw, auth("other"));
    assert_eq!(desktop(&core).sent.borrow().len(), 1);
}

#[test]
fn a_delayed_background_countdown_does_not_count_as_an_explicit_cancel() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    core.recover_tick();
    core.ready_countdown().unwrap();
    core.recovery.warning.as_mut().unwrap().last = ms() - 12000;
    core.recover_tick();
    assert!(!core.recovery.counting());
    assert_eq!(core.recovery.journal["handled"], json!([]));
    assert!(desktop(&core).events.borrow().is_empty());
    retry(&mut core);
    assert!(core.recovery.counting());
    assert_eq!(core.cancel_countdown().unwrap(), true);
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert_eq!(
        core.recovery.journal["handled"],
        json!(["demo:failed-turn"])
    );
}

fn add_history(core: &Core) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(core.store.home.join("state_1.sqlite")).unwrap();
    db.execute_batch(
        "ALTER TABLE threads ADD COLUMN source TEXT DEFAULT 'vscode';
                      ALTER TABLE threads ADD COLUMN originator TEXT DEFAULT 'Codex Desktop';",
    )
    .unwrap();
    let history =
        rusqlite::Connection::open(core.store.home.join("thread_history_1.sqlite")).unwrap();
    history.execute_batch("CREATE TABLE thread_turns(thread_id TEXT,status TEXT, completed_at INTEGER,rollout_ordinal INTEGER);").unwrap();
    history
        .execute(
            "INSERT INTO thread_turns VALUES('demo','failed',?1,1)",
            [ms() / 1000 - 5],
        )
        .unwrap();
    history
}

#[test]
fn a_background_root_outside_the_sidebar_is_verified_against_the_live_desktop() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    let _history = add_history(&core);
    behind(&core);
    *desktop(&core).recent.borrow_mut() = json!({"threads":[local("front")]});
    // A read-only database hit must not override a more recent desktop turn.
    desktop(&core).turns.borrow_mut()["demo"] =
        json!({"id":"newer","status":"completed","completedAt":ms()/1000});
    core.recover_tick();
    assert!(!core.recovery.counting());
    desktop(&core).turns.borrow_mut()["demo"] = failed("hidden", 5);
    retry(&mut core);
    expire(&mut core, &target);
    core.recover_tick();
    assert_eq!(desktop(&core).sent.borrow().len(), 1);
    assert_eq!(desktop(&core).sent.borrow()[0]["threadId"], "demo");
}

#[test]
fn history_skips_archived_non_desktop_and_superseded_failures() {
    for reason in ["archived", "child", "cli", "newer"] {
        let (_tmp, mut core, target) = fixture();
        enable(&mut core, &target, true);
        let history = add_history(&core);
        behind(&core);
        *desktop(&core).recent.borrow_mut() = json!({"threads":[local("front")]});
        let db = rusqlite::Connection::open(core.store.home.join("state_1.sqlite")).unwrap();
        db.execute(
            "INSERT INTO threads VALUES('front',0,?1,'vscode','Codex Desktop')",
            [ms() / 1000],
        )
        .unwrap();
        match reason {
            "archived" => db
                .execute_batch("UPDATE threads SET archived=1 WHERE id='demo'")
                .unwrap(),
            "child" => db
                .execute_batch("UPDATE threads SET source='subagent' WHERE id='demo'")
                .unwrap(),
            "cli" => db
                .execute_batch("UPDATE threads SET originator='cli' WHERE id='demo'")
                .unwrap(),
            _ => {
                history
                    .execute(
                        "INSERT INTO thread_turns VALUES('demo','completed',?1,2)",
                        [ms() / 1000],
                    )
                    .unwrap();
            }
        }
        core.recover_tick();
        assert!(!core.recovery.counting(), "{reason}");
        assert!(desktop(&core).events.borrow().is_empty());
    }
}

#[test]
fn newest_actual_interruption_wins_over_list_order_and_prior_logins_are_ignored() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    behind(&core);
    desktop(&core).turns.borrow_mut()["front"] = failed("older", 55);
    core.recover_tick();
    assert_eq!(
        core.recovery.warning.as_ref().unwrap().batch[0]["turnId"],
        "background"
    );
    desktop(&core).turns.borrow_mut()["demo"] =
        json!({"id":"user-continued","status":"completed","completedAt":ms()/1000});
    expire(&mut core, &target);
    assert!(desktop(&core).events.borrow().is_empty());
    desktop(&core).turns.borrow_mut()["front"] = failed("old-account", 180);
    retry(&mut core);
    assert!(!core.recovery.counting());
    assert!(desktop(&core).sent.borrow().is_empty());
}

#[test]
fn queued_messages_delay_automatic_recovery_until_the_queue_clears() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    behind(&core);
    let db = rusqlite::Connection::open(core.store.home.join("queue_1.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE queued_items(id); INSERT INTO queued_items VALUES('queued');")
        .unwrap();
    core.recover_tick();
    assert!(!core.recovery.counting());
    assert_eq!(core.recovery.journal["handled"], json!([]));
    assert!(desktop(&core).events.borrow().is_empty());
    db.execute_batch("DELETE FROM queued_items").unwrap();
    retry(&mut core);
    expire(&mut core, &target);
    core.recover_tick();
    assert_eq!(desktop(&core).sent.borrow()[0]["threadId"], "demo");
}

#[test]
fn extra_quota_room_precedes_earlier_reset_and_live_quota_overrules_cache() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    let low = add_backup(&mut core, "low", 90);
    let phantom = add_backup(&mut core, "phantom", 120);
    let best = add_backup(&mut core, "best", 1200);
    core.store
        .edit(|idx| {
            idx["accounts"][2]["quotaSnapshot"]["weekly"] =
                json!({"usedPercent":94,"resetsAt":ms()/1000+36000});
            idx["accounts"][3]["quotaSnapshot"]["session"]["usedPercent"] = json!(1);
            Ok(())
        })
        .unwrap();
    let q = core.recovery.quotas.as_mut().unwrap();
    q[&low]["weekly"] = json!({"usedPercent":94,"resetsAt":ms()/1000+36000});
    q[&phantom] = json!({"allowed":false});
    q[&best]["weekly"] = json!({"usedPercent":17,"resetsAt":ms()/1000+7200});
    core.recover_tick();
    assert_eq!(
        core.recovery.warning.as_ref().unwrap().details["remainingPercent"],
        83
    );
    expire(&mut core, &best);
    assert_eq!(core.store.current().unwrap().raw, auth("best"));
}

#[test]
fn all_empty_waits_for_recovery_then_selects_the_only_working_account() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    let alt = add_backup(&mut core, "other", 600);
    let usable = core.recovery.quotas.as_ref().unwrap()[&target].clone();
    core.recovery.quotas.as_mut().unwrap()[&target] = json!({"allowed":false});
    core.recovery.quotas.as_mut().unwrap()[&alt] =
        json!({"session":{"usedPercent":98,"resetsAt":ms()/1000+600}});
    core.recover_tick();
    assert_eq!(core.recovery.status(true)["state"], "waiting");
    assert!(core.recovery.retry > ms());
    assert!(core.recovery.journal["pending"].is_null());
    assert!(desktop(&core).events.borrow().is_empty());
    core.recovery.quotas.as_mut().unwrap()[&target] = usable;
    retry(&mut core);
    expire(&mut core, &target);
    core.recover_tick();
    assert_eq!(desktop(&core).sent.borrow().len(), 1);
}

#[test]
fn manual_opt_in_never_scans_past_the_first_recent_task() {
    let (_tmp, mut core, target) = fixture();
    behind(&core);
    assert!(core
        .scan_jobs(ms() - 90_000, jobs::Scan::Manual)
        .unwrap()
        .is_empty());
    assert!(!core.switch_and_resume(&target).unwrap());
    assert!(desktop(&core).events.borrow().is_empty());
}

#[test]
fn a_resumed_turn_can_exhaust_the_first_account_later_while_in_background() {
    let (_tmp, mut core, first) = fixture();
    enable(&mut core, &first, false);
    core.recover_tick();
    expire(&mut core, &first);
    core.recover_tick();
    assert_eq!(
        core.store.index["activeAccountId"],
        core.store.rows()[0]["id"]
    );
    *desktop(&core).turn.borrow_mut() = json!({"id":"resumed-turn","status":"inProgress","startedAt":ms()/1000,
        "items":[{"type":"userMessage","content":[{"type":"text","text":jobs::prompt(&V::Null)}]}]});
    core.recovery.journal["pending"]["jobs"][0]["sentAt"] = json!(ms() - 20000);
    core.recover_tick();
    core.recover_tick();
    assert_eq!(core.recovery.status(true)["state"], "resumed");
    core.store
        .edit(|idx| {
            idx["accounts"][0]["lastSwitchedAt"] = iso(ms() - 60000);
            Ok(())
        })
        .unwrap();
    let another = add_backup(&mut core, "next", 7200);
    core.recovery.quotas.as_mut().unwrap()[&first] = json!({"allowed":false});
    behind(&core);
    desktop(&core).turns.borrow_mut()["demo"] = failed("resumed-turn", 2);
    core.recover_tick();
    expire(&mut core, &another);
    core.recover_tick();
    assert_eq!(core.store.index["activeAccountId"], another);
    assert_eq!(
        core.recovery.journal["handled"],
        json!(["demo:failed-turn", "demo:resumed-turn"])
    );
    let sent = desktop(&core).sent.borrow();
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|m| m["threadId"] == "demo"));
}

#[test]
fn an_expiring_target_cannot_force_a_switch_when_its_identity_changes() {
    let (_tmp, mut core, target) = fixture();
    enable(&mut core, &target, true);
    core.recover_tick();
    let other = add_backup(&mut core, "valid", 3600);
    core.recovery.quotas.as_mut().unwrap()[&target]["authFingerprint"] = json!("changed");
    expire(&mut core, &target);
    assert!(desktop(&core).events.borrow().is_empty());
    core.recover_tick();
    expire(&mut core, &other);
    core.recover_tick();
    assert_eq!(core.store.current().unwrap().raw, auth("valid"));
    assert_eq!(desktop(&core).sent.borrow().len(), 1);
}
