mod common;

use common::*;
use engine::{SyncState, Trigger};

#[test]
fn starting_a_watched_program_pulls_what_the_other_machine_pushed() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&[]);
    w.mac_pushes("WTF/Account/ME/SavedVariables/QoL.lua", "QoLDB = { mac = true }\n", "Mac change");

    w.running(&["Wow.exe", "Battle.net.exe"]);

    assert_eq!(
        read(&w.pc, "WTF/Account/ME/SavedVariables/QoL.lua"),
        "QoLDB = { mac = true }\n"
    );
    assert_eq!(head(&w.pc), w.remote_head());
}

#[test]
fn after_quitting_the_remote_has_every_new_changed_and_deleted_file() {
    let w = World::new();
    commit_file(&w.pc, "WTF/Config.wtf", "SET old 1\n", "Add config");
    git(&w.pc, &["push", "origin", "main"]);
    w.watch(&["Wow.exe"]);
    w.running(&[]);
    w.running(&["Wow.exe"]);

    write(&w.pc, "WTF/Account/ME/SavedVariables/QoL.lua", "QoLDB = {}\n");
    write(&w.pc, "README.md", "settings, changed in game\n");
    std::fs::remove_file(w.pc.join("WTF/Config.wtf")).unwrap();
    w.running(&[]);

    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(porcelain(&w.pc), "");
    let files = git(&w.remote, &["ls-tree", "-r", "--name-only", "main"]);
    assert_eq!(files, "README.md\nWTF/Account/ME/SavedVariables/QoL.lua");
    assert_eq!(git(&w.remote, &["show", "main:README.md"]), "settings, changed in game");
    assert_eq!(w.status().state, SyncState::Idle);
    let last = w.status().last.expect("a Sync happened");
    assert_eq!(last.result, Ok("Committed 3 files, pushed 1 commit".to_string()));
}

#[test]
fn the_default_commit_message_names_the_machine_date_and_24_hour_time() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&["Wow.exe"]);
    write(&w.pc, "a.txt", "a\n");

    w.running(&[]);

    assert_eq!(log_messages(&w.remote, "main")[0], "Sync from gaming-pc 2026-03-07 09:05");
}

#[test]
fn a_custom_commit_message_has_its_placeholders_filled_in() {
    let w = World::new();
    w.watch_with_message(&["Wow.exe"], "{date} {time}: settings of {host} ({host})");
    w.running(&["Wow.exe"]);
    write(&w.pc, "a.txt", "a\n");

    w.running(&[]);

    assert_eq!(
        log_messages(&w.remote, "main")[0],
        "2026-03-07 09:05: settings of gaming-pc (gaming-pc)"
    );
}

#[test]
fn running_retail_and_classic_at_once_is_one_session() {
    let w = World::new();
    w.watch(&["Wow.exe", "WowClassic.exe"]);
    w.running(&[]);

    w.running(&["Wow.exe"]);
    w.running(&["Wow.exe", "WowClassic.exe"]);
    w.running(&["WowClassic.exe"]);
    w.running(&["WowClassic.exe", "Discord.exe"]);
    w.running(&[]);

    assert_eq!(w.syncs(), vec![Trigger::SessionStart, Trigger::SessionEnd]);
}

#[test]
fn watched_programs_match_without_case_or_exe() {
    let w = World::new();
    w.watch(&["Wow.exe", "World of Warcraft"]);
    w.running(&[]);

    w.running(&["WOW.EXE"]);
    w.running(&[]);
    w.running(&["World of Warcraft"]);
    w.running(&[]);

    assert_eq!(
        w.syncs(),
        vec![Trigger::SessionStart, Trigger::SessionEnd, Trigger::SessionStart, Trigger::SessionEnd]
    );
}

#[test]
fn a_folder_inside_a_checkout_is_its_repository_and_any_other_folder_is_refused() {
    let w = World::new();
    write(&w.pc, "WTF/Account/x.lua", "x\n");

    assert_eq!(engine::repository_root(&w.pc.join("WTF").join("Account")), Ok(w.pc.clone()));
    let outside = w.root.join("not-a-checkout");
    std::fs::create_dir_all(&outside).unwrap();
    let refused = engine::repository_root(&outside).unwrap_err();
    assert!(refused.contains("is not a git checkout"), "{refused}");
}

#[test]
fn a_game_already_running_when_the_engine_starts_gets_only_the_end_sync() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.mac_pushes("mac.txt", "mac\n", "Mac change");

    w.running(&["Wow.exe"]);
    assert_eq!(w.syncs(), vec![]);
    assert!(!w.pc.join("mac.txt").exists(), "no Pull under a running game");

    write(&w.pc, "a.txt", "a\n");
    w.running(&[]);

    assert_eq!(w.syncs(), vec![Trigger::SessionEnd]);
    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(read(&w.pc, "mac.txt"), "mac\n");
}
