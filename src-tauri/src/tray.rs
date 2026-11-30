//! The tray icon and its menu, and the notifications: they only render what
//! the Engine reports.

use std::path::Path;

use engine::{ErrorKind, Notification, NotificationKind, RepoStatus, SyncState, Trigger};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_notification::NotificationExt;

use crate::AppState;

const TRAY: &str = "main";

const IDLE: &[u8] = include_bytes!("../icons/tray-idle.png");
const SYNCING: &[u8] = include_bytes!("../icons/tray-syncing.png");
const ERROR: &[u8] = include_bytes!("../icons/tray-error.png");

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(TRAY)
        .icon_templated(Image::from_bytes(IDLE)?)
        .tooltip("gitAutomator")
        .menu(&menu(app)?)
        .show_menu_on_left_click(true)
        .on_menu_event(on_menu)
        .build(app)?;
    Ok(())
}

/// Redraws the icon and the menu from the Engine's statuses.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else { return };
    let statuses = app.state::<AppState>().engine.statuses();
    let (icon, template) = if statuses.iter().any(|s| s.state == SyncState::Syncing) {
        (SYNCING, false)
    } else if statuses.iter().any(|s| s.state == SyncState::Error) {
        (ERROR, false)
    } else {
        (IDLE, true)
    };
    if let Ok(image) = Image::from_bytes(icon) {
        // The idle icon follows the menu bar's colours on macOS; the others keep theirs.
        let _ = if template { tray.set_icon_templated(Some(image)) } else { tray.set_icon(Some(image)) };
    }
    let tooltip = statuses.iter().map(status_line).collect::<Vec<_>>().join("\n");
    let _ = tray.set_tooltip(Some(if tooltip.is_empty() { "gitAutomator".to_string() } else { tooltip }));
    if let Ok(menu) = menu(app) {
        let _ = tray.set_menu(Some(menu));
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let state = app.state::<AppState>();
    let statuses = state.engine.statuses();
    let start_at_login = state.config.lock().map(|c| c.start_at_login).unwrap_or(true);

    let menu = Menu::new(app)?;
    if statuses.is_empty() {
        menu.append(&MenuItem::with_id(app, "none", "No Watches yet", false, None::<&str>)?)?;
    }
    for status in &statuses {
        menu.append(&MenuItem::with_id(app, "status", truncate(&status_line(status), 80), false, None::<&str>)?)?;
    }
    match statuses.len() {
        0 => {}
        1 => menu.append(&MenuItem::with_id(app, "sync:0", "Sync now", true, None::<&str>)?)?,
        _ => {
            let sub = Submenu::with_id(app, "sync", "Sync now", true)?;
            sub.append(&MenuItem::with_id(app, "sync:all", "All Repositories", true, None::<&str>)?)?;
            for (i, status) in statuses.iter().enumerate() {
                sub.append(&MenuItem::with_id(app, format!("sync:{i}"), repo_name(&status.repository), true, None::<&str>)?)?;
            }
            menu.append(&sub)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "options", "Options…", true, None::<&str>)?)?;
    menu.append(&CheckMenuItem::with_id(app, "start-at-login", "Start at login", true, start_at_login, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(app, "open-log", "Open log", true, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?)?;
    Ok(menu)
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    let state = app.state::<AppState>();
    match event.id().as_ref() {
        "options" => crate::open_options(app),
        "start-at-login" => crate::toggle_start_at_login(app),
        "open-log" => crate::open_log(app),
        "quit" => app.exit(0),
        "sync:all" => {
            for status in state.engine.statuses() {
                state.engine.sync_now(&status.repository);
            }
        }
        id => {
            if let Some(i) = id.strip_prefix("sync:").and_then(|i| i.parse::<usize>().ok())
                && let Some(status) = state.engine.statuses().get(i)
            {
                state.engine.sync_now(&status.repository);
            }
        }
    }
}

pub fn notify(app: &AppHandle, n: &Notification) {
    let name = repo_name(&n.repository);
    let dont_log_in = if n.trigger == Trigger::SessionStart { " Don't log in yet." } else { "" };
    let (title, body) = match n.kind {
        NotificationKind::StartSyncFailed => (
            format!("{name}: Sync failed. Don't log in yet"),
            format!("Your settings may be stale. {}", n.error),
        ),
        NotificationKind::PullUndone => (
            format!("{name}: Pull undone after a conflict"),
            format!("{}. Resolve it by hand, then use Sync now.{dont_log_in}", n.error.message),
        ),
        NotificationKind::SyncFailed if n.error.kind == ErrorKind::NoUpstream => {
            (format!("{name}: Sync failed"), n.error.message.clone())
        }
        NotificationKind::SyncFailed => (format!("{name}: Sync failed"), n.error.to_string()),
    };
    let _ = app.notification().builder().title(title).body(body).show();
}

fn status_line(status: &RepoStatus) -> String {
    let name = repo_name(&status.repository);
    if status.state == SyncState::Syncing {
        return format!("{name}: syncing…");
    }
    match &status.last {
        None => format!("{name}: not synced yet"),
        Some(last) => {
            let today = chrono::Local::now().date_naive();
            let when = if last.at.date() == today {
                last.at.format("%H:%M").to_string()
            } else {
                last.at.format("%Y-%m-%d %H:%M").to_string()
            };
            match &last.result {
                Ok(summary) => format!("{name}: {summary} ({when})"),
                Err(err) => format!("{name}: {err} ({when})"),
            }
        }
    }
}

fn repo_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max - 1).collect::<String>() + "…"
    }
}
