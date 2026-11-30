mod common;

use std::thread;
use std::time::Duration;

use common::*;
use engine::{ErrorKind, NotificationKind, Step, SyncState, Trigger};

#[test]
fn a_pull_that_would_conflict_is_undone_and_reported() {
    let w = World::new();
    write(&w.pc, "README.md", "an edit set aside\n");
    git(&w.pc, &["stash", "push", "-m", "keep me"]);
    commit_file(&w.pc, "README.md", "pc version\n", "PC edits README");
    w.mac_pushes("README.md", "mac version\n", "Mac edits README");
    let pc_head = head(&w.pc);
    let remote_head = w.remote_head();
    w.watch(&["Wow.exe"]);
    w.running(&[]);

    w.running(&["Wow.exe"]);

    assert_eq!(head(&w.pc), pc_head, "the local commits are as they were");
    assert_eq!(read(&w.pc, "README.md"), "pc version\n");
    assert_eq!(porcelain(&w.pc), "");
    assert_eq!(git(&w.pc, &["stash", "list", "--format=%s"]), "On main: keep me");
    let rebase_dir = git(&w.pc, &["rev-parse", "--git-path", "rebase-merge"]);
    assert!(!w.pc.join(rebase_dir).exists(), "no rebase left half done");
    assert_eq!(w.remote_head(), remote_head, "nothing pushed");

    let status = w.status();
    assert_eq!(status.state, SyncState::Error);
    let error = status.last.unwrap().result.unwrap_err();
    assert_eq!((error.step, error.kind), (Step::Pull, ErrorKind::Conflict));
    assert_eq!(error.message, "Pull undone: conflict in README.md");

    let notes = w.notifications();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, NotificationKind::PullUndone);
    assert_eq!(notes[0].trigger, Trigger::SessionStart);
}

#[test]
fn a_push_rejected_because_the_other_machine_pushed_first_is_retried_once() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&["Wow.exe"]);
    w.mac_pushes("mac.txt", "mac\n", "Mac change");
    // Right after this Sync's Pull replayed its commit, the Mac pushes again,
    // so the Push that follows is rejected.
    install_hook(
        &w.pc,
        "post-rewrite",
        &format!(
            "[ -e '{marker}' ] && exit 0\n\
             touch '{marker}'\n\
             unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX\n\
             cd '{mac}' && echo late > late.txt && git add -A && \
             git commit -q -m 'Mac pushes during the Sync' && git push -q origin main\n",
            marker = sh_path(&w.root.join("mac-pushed")),
            mac = sh_path(&w.mac),
        ),
    );
    write(&w.pc, "pc.txt", "pc\n");

    w.running(&[]);

    assert!(w.root.join("mac-pushed").exists(), "the Mac pushed mid-Sync");
    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(
        log_messages(&w.remote, "main")[..3],
        ["Sync from gaming-pc 2026-03-07 09:05", "Mac pushes during the Sync", "Mac change"]
    );
    let last = w.status().last.unwrap();
    assert_eq!(last.result, Ok("Committed 1 file, pulled 2 commits, pushed 1 commit".to_string()));
    assert!(w.notifications().is_empty());
}

#[test]
fn a_git_lock_held_briefly_is_waited_out() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    write(&w.pc, "pc.txt", "pc\n");
    let lock = w.pc.join(".git").join("index.lock");
    std::fs::write(&lock, "").unwrap();
    let held = lock.clone();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        std::fs::remove_file(held).unwrap();
    });

    w.sync_now();
    releaser.join().unwrap();

    assert_eq!(w.status().state, SyncState::Idle);
    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(porcelain(&w.pc), "");
}

#[test]
fn a_git_lock_held_for_good_fails_cleanly() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    write(&w.pc, "pc.txt", "pc\n");
    let lock = w.pc.join(".git").join("index.lock");
    std::fs::write(&lock, "").unwrap();
    let pc_head = head(&w.pc);
    let remote_head = w.remote_head();

    w.sync_now();

    assert!(lock.exists(), "someone else's lock is left alone");
    assert_eq!(head(&w.pc), pc_head);
    assert_eq!(w.remote_head(), remote_head);
    assert_eq!(read(&w.pc, "pc.txt"), "pc\n");
    let error = w.status().last.unwrap().result.unwrap_err();
    assert_eq!(error.step, Step::CommitAll);
    assert!(error.message.contains("index.lock"), "{}", error.message);
    let notes = w.notifications();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, NotificationKind::SyncFailed);
}

#[test]
fn a_branch_without_an_upstream_is_an_error_and_nothing_is_committed() {
    let w = World::new();
    git(&w.pc, &["switch", "-q", "-c", "local-only"]);
    write(&w.pc, "pc.txt", "pc\n");
    let pc_head = head(&w.pc);
    w.watch(&["Wow.exe"]);
    w.running(&[]);

    w.running(&["Wow.exe"]);

    assert_eq!(head(&w.pc), pc_head);
    assert_eq!(porcelain(&w.pc), "?? pc.txt");
    let error = w.status().last.unwrap().result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::NoUpstream);
    assert!(error.message.contains("local-only"), "{}", error.message);
    let notes = w.notifications();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, NotificationKind::StartSyncFailed);
}

#[test]
fn the_error_state_clears_after_a_later_successful_sync() {
    let w = World::new();
    git(&w.pc, &["switch", "-q", "-c", "local-only"]);
    w.watch(&["Wow.exe"]);
    w.sync_now();
    assert_eq!(w.status().state, SyncState::Error);

    git(&w.pc, &["branch", "-u", "origin/main"]);
    write(&w.pc, "pc.txt", "pc\n");
    w.sync_now();

    assert_eq!(w.status().state, SyncState::Idle);
    assert!(w.status().last.unwrap().result.is_ok());
    assert_eq!(git(&w.remote, &["show", "main:pc.txt"]), "pc");
}

#[test]
fn a_start_sync_while_offline_warns_and_the_next_session_catches_up() {
    let w = World::new();
    w.watch(&["Wow.exe"]);
    w.running(&[]);
    let offline = w.root.join("remote-offline.git");
    std::fs::rename(&w.remote, &offline).unwrap();

    w.running(&["Wow.exe"]);
    let notes = w.notifications();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, NotificationKind::StartSyncFailed);
    assert_eq!(notes[0].error.step, Step::Pull);

    write(&w.pc, "WTF/SavedVariables.lua", "played offline\n");
    w.running(&[]);
    assert_eq!(w.status().state, SyncState::Error);
    assert_eq!(w.notifications()[0].kind, NotificationKind::SyncFailed);

    std::fs::rename(&offline, &w.remote).unwrap();
    w.mac_pushes("mac.txt", "mac\n", "Mac change");
    w.running(&["Wow.exe"]);

    assert_eq!(w.status().state, SyncState::Idle);
    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(git(&w.remote, &["show", "main:WTF/SavedVariables.lua"]), "played offline");
    assert_eq!(read(&w.pc, "mac.txt"), "mac\n");
}

#[test]
fn changes_left_over_from_a_session_without_an_end_sync_are_committed_at_the_next_start() {
    let w = World::new();
    // The machine shut down mid-Session: the game wrote its files, no end Sync ran.
    write(&w.pc, "WTF/SavedVariables.lua", "left over\n");
    w.mac_pushes("mac.txt", "mac\n", "Mac change");
    w.watch(&["Wow.exe"]);
    w.running(&[]);

    w.running(&["Wow.exe"]);

    assert_eq!(w.remote_head(), head(&w.pc));
    assert_eq!(git(&w.remote, &["show", "main:WTF/SavedVariables.lua"]), "left over");
    assert_eq!(read(&w.pc, "mac.txt"), "mac\n");
    assert_eq!(
        log_messages(&w.remote, "main")[..2],
        ["Sync from gaming-pc 2026-03-07 09:05", "Mac change"]
    );
}
