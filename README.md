# gitAutomator

A small tray app for Windows and macOS that Syncs a git Repository when its
Watched programs start and exit: for example, a World of Warcraft settings
repository when WoW starts and when it quits. A Sync is Commit all (when
there are changes), then Pull (replaying local commits on top; undone if it
would conflict), then Push. The app stays quiet in the tray and only tells
you when something went wrong.

Vocabulary is in [GLOSSARY.md](GLOSSARY.md), decisions in [docs/adr/](docs/adr/).

## Using it

1. Clone the Repository, set your git name and email, and make sure
   `git pull` and `git push` work from a terminal (credentials, upstream).
   gitAutomator never clones, sets up credentials or switches branches.
2. Start gitAutomator. On the first start the options page opens: add a
   Watch, choose the Repository folder and add the Watched programs
   (`Wow.exe`, `WowClassic.exe`, or on macOS the Watched program's binary name; *Pick
   from running programs* lists what is running now).
3. Play. The tray menu shows each Repository's last Sync; *Sync now* Syncs by
   hand, for example after resolving a conflict. *Open log* has the full git
   output of every Sync.

A Pull that would conflict is undone and reported: resolve it by hand, then
use *Sync now*.

## Developing

Needs Rust (stable), Node 22 and git.

```bash
npm ci
```

```bash
cargo test -p engine
```

```bash
npx tauri dev
```

- `engine/` is the core and the only code with logic; its tests drive it
  against real git repositories in temporary folders.
- `src-tauri/` is the tray app: the poller, the tray, the log and the
  options page's commands. `ui/` is the options page (plain HTML/TS).

Running the app (also `tauri dev`) turns on *Start at login* for that binary
on its first start; switch it off in the tray menu when you are done.

## Releasing

Push a tag `X.Y.Z` (no `v` prefix). The release workflow builds an unsigned
Windows installer and an unsigned macOS `.dmg` and attaches them to the
tag's GitHub release. Other tags are refused.
