# Detect Watched programs instead of launching them

gitAutomator notices that a Watched program started (by checking the process list every ~2 s) and Syncs then. It does not launch the game itself after Syncing. So the start Sync races the game: it runs while WoW sits on its login screen. WoW reads `WTF/Account` and SavedVariables only at login and when entering the world, so a Sync of a few seconds finishes in time, and a failure is shown as a notification telling the user not to log in yet. A launcher would close that race, but it would have to replace the Battle.net and Steam shortcuts the user starts games from, and it wouldn't be generic across Watches.

## Consequences

- If the tool starts while a Watched program is already running, that Session has no start Sync. It only gets the end Sync.
- If the machine shuts down mid-Session, no end Sync runs. The next start Sync commits what was left (Commit all comes first in a Sync).
