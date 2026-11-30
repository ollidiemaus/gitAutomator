# gitAutomator

A small tray app for Windows and macOS that keeps a git checkout in step with its remote whenever a chosen program, such as World of Warcraft, starts or exits. It shares its vocabulary with `decky-git-client`, which does the same job on the Steam Deck by hand.

## Language

**Repository**:
An existing git checkout on this machine that a Watch keeps in step. The tool never creates or clones one.
_Avoid_: Repo config, project, folder

**Watch**:
A pairing of one or more Watched programs with one Repository: when they start or exit, that Repository is Synced.
_Avoid_: Rule, trigger, profile

**Watched program**:
A program, named by its executable, whose starting and exiting a Watch reacts to. One game can mean several of them (`Wow.exe`, `WowClassic.exe`, ...).
_Avoid_: App, process, game

**Session**:
The span from when the first of a Watch's Watched programs starts to when the last one exits. Running two of them at once is still one Session.
_Avoid_: Play session, run

**Sync**:
Commit all (when there are changes), then Pull, then Push, stopping at the first step that fails. A Watch Syncs its Repository when a Session starts and when it ends.
_Avoid_: Update, refresh

**Commit all**:
Recording every change in a Repository as one commit: new, modified and deleted files alike.
_Avoid_: Stage, add untracked

**Pull**:
Bringing the remote's commits into a Repository, replaying local commits on top. A Pull that would conflict is undone, leaving the Repository as it was, and the user resolves it by hand.
_Avoid_: Update, merge

**Default commit message**:
The message Commit all uses for a Repository. It may contain placeholders (`{host}`, `{date}`, `{time}` as 24-hour `HH:mm`) that are filled in when the commit is made. It starts as `Sync from {host} {date} {time}`.
_Avoid_: Commit template, preset message
