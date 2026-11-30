mod common;

use common::*;
use engine::{SyncState, Trigger, Watch};

#[test]
fn syncs_requested_during_a_sync_collapse_into_one_follow_up() {
    let w = World::new();
    w.watch(&["Wow.exe"]);

    w.engine.sync_now(&w.pc);
    w.engine.sync_now(&w.pc);
    w.engine.sync_now(&w.pc);
    w.engine.sync_now(&w.pc);
    w.engine.wait_idle();

    assert_eq!(w.syncs(), vec![Trigger::Manual, Trigger::Manual]);
    assert_eq!(w.status().state, SyncState::Idle);
}

#[test]
fn a_quick_start_and_quit_with_a_sync_now_between_still_gets_its_end_sync() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.engine.snapshot(&[] as &[&str]);

    w.engine.snapshot(&["Wow.exe"]);
    w.engine.snapshot(&[] as &[&str]);
    w.engine.sync_now(&w.pc);
    w.engine.wait_idle();

    assert_eq!(w.syncs(), vec![Trigger::SessionStart, Trigger::SessionEnd]);
}

#[test]
fn editing_a_watch_mid_session_keeps_the_session() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&[]);
    w.running(&["Wow.exe"]);

    w.watch_with_message(&["wow.exe"], "Played on {host}");
    write(&w.pc, "a.txt", "a\n");
    w.running(&[]);

    assert_eq!(w.syncs(), vec![Trigger::SessionStart, Trigger::SessionEnd]);
    assert_eq!(log_messages(&w.remote, "main")[0], "Played on gaming-pc");
}

#[test]
fn a_watch_added_while_its_game_runs_waits_for_the_game_to_exit() {
    let w = World::new();
    w.engine.set_watches(vec![]);
    w.running(&["Wow.exe"]);

    w.watch(&["Wow.exe"]);
    w.running(&["Wow.exe"]);
    assert_eq!(w.syncs(), vec![]);
    w.running(&[]);

    assert_eq!(w.syncs(), vec![Trigger::SessionEnd]);
}

#[test]
fn a_removed_watch_no_longer_syncs() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&[]);

    w.engine.set_watches(Vec::<Watch>::new());
    w.running(&["Wow.exe"]);
    w.engine.sync_now(&w.pc);
    w.engine.wait_idle();

    assert_eq!(w.syncs(), vec![]);
    assert!(w.engine.statuses().is_empty());
}
