# Rust and Tauri v2 for the tray app

gitAutomator is a tray app with a small options window that runs on Windows and macOS. We build it with Rust and Tauri v2, and the options page is plain HTML/TS with no framework. Tauri's official plugins already cover what we'd otherwise write by hand: start at login, notifications and single instance. Its tray and window share one event loop on both OSes, and the download stays around 5–10 MB.

## Considered Options

- **Rust with `tray-icon` + `egui`**: no webview, but we would write the tray/window event-loop glue and autostart ourselves, and egui looks out of place next to native apps.
- **Go with `systray` and a config file**: the smallest of all, but it has no real options page, which was a requirement.
- **C#/.NET**: good on Windows, poor on macOS.
