// No console window next to the tray app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod log;
mod poller;
mod tray;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use config::{Config, WatchConfig};
use engine::{DEFAULT_COMMIT_MESSAGE, Engine, EngineOptions, Event};
use serde::Serialize;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_opener::OpenerExt;

pub struct AppState {
    pub engine: Arc<Engine>,
    pub config: Mutex<Config>,
    config_path: PathBuf,
    log: Arc<log::SyncLog>,
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| open_options(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            get_options,
            check_repository,
            running_programs,
            save_watches
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            start(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("gitAutomator starts")
        .run(|_app, event| {
            // Closing the options window must not quit the tray app; only Quit does.
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}

fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let config_path = app.path().app_config_dir()?.join("config.json");
    let first_start = !config_path.exists();
    let config = Config::load(&config_path).unwrap_or_default();
    let log = Arc::new(log::SyncLog::new(&app.path().app_log_dir()?));

    let (engine, events) = Engine::new(EngineOptions::new(host_name()));
    engine.set_watches(config.engine_watches());
    let engine = Arc::new(engine);
    app.manage(AppState {
        engine: Arc::clone(&engine),
        config: Mutex::new(config.clone()),
        config_path: config_path.clone(),
        log: Arc::clone(&log),
    });
    if first_start {
        let _ = config.save(&config_path);
    }
    apply_start_at_login(app, config.start_at_login);
    log.note(&format!("gitAutomator {} started", app.package_info().version));

    tray::create(app)?;
    let handle = app.clone();
    thread::Builder::new().name("events".into()).spawn(move || {
        for event in events {
            match &event {
                Event::SyncStarted { .. } => {}
                Event::SyncFinished { repository, trigger, result, log: git } => {
                    log.sync(repository, *trigger, result, git);
                }
                Event::Notify(n) => tray::notify(&handle, n),
            }
            tray::refresh(&handle);
        }
    })?;
    poller::spawn(engine);

    if first_start || config.watches.is_empty() {
        open_options(app);
    }
    Ok(())
}

/// The machine name commits are signed with, as `{host}`.
fn host_name() -> String {
    let name = sysinfo::System::host_name().unwrap_or_else(|_| "unknown".to_string());
    name.strip_suffix(".local").map(str::to_string).unwrap_or(name)
}

pub fn open_options(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("options") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, "options", WebviewUrl::App("index.html".into()))
        .title("gitAutomator Options")
        .inner_size(720.0, 600.0)
        .min_inner_size(540.0, 420.0)
        .build();
    if let Ok(window) = built {
        let _ = window.set_focus();
    }
}

pub fn toggle_start_at_login(app: &AppHandle) {
    let state = app.state::<AppState>();
    let config = {
        let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
        config.start_at_login = !config.start_at_login;
        config.clone()
    };
    if let Err(err) = config.save(&state.config_path) {
        state.log.note(&format!("Could not save the settings: {err}"));
    }
    apply_start_at_login(app, config.start_at_login);
    tray::refresh(app);
}

fn apply_start_at_login(app: &AppHandle, on: bool) {
    let autolaunch = app.autolaunch();
    let result = match (on, autolaunch.is_enabled().unwrap_or(false)) {
        (true, false) => autolaunch.enable(),
        (false, true) => autolaunch.disable(),
        _ => Ok(()),
    };
    if let Err(err) = result {
        app.state::<AppState>().log.note(&format!("Could not change Start at login: {err}"));
    }
}

pub fn open_log(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.log.touch();
    let path = state.log.path().to_string_lossy().into_owned();
    if let Err(err) = app.opener().open_path(path, None::<&str>) {
        state.log.note(&format!("Could not open the log: {err}"));
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OptionsView {
    watches: Vec<WatchConfig>,
    default_commit_message: &'static str,
}

#[tauri::command]
fn get_options(state: tauri::State<'_, AppState>) -> OptionsView {
    let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
    OptionsView { watches: config.watches.clone(), default_commit_message: DEFAULT_COMMIT_MESSAGE }
}

/// The top folder of the git checkout a picked folder is in, or why it is not one.
#[tauri::command(async)]
fn check_repository(path: PathBuf) -> Result<PathBuf, String> {
    engine::repository_root(&path)
}

#[tauri::command(async)]
fn running_programs() -> Result<Vec<String>, String> {
    let mut system = sysinfo::System::new().map_err(|e| format!("can't read the process list: {e}"))?;
    let mut names = poller::running_programs(&mut system);
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

#[tauri::command(async)]
fn save_watches(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    watches: Vec<WatchConfig>,
) -> Result<Vec<WatchConfig>, String> {
    let watches = config::validate(watches)?;
    let config = {
        let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
        config.watches = watches.clone();
        config.clone()
    };
    config.save(&state.config_path)?;
    state.engine.set_watches(config.engine_watches());
    tray::refresh(&app);
    Ok(watches)
}
