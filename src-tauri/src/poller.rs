//! Takes a snapshot of the running programs every ~2 s and hands it to the
//! Engine (ADR 0003). No logic of its own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use engine::Engine;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const EVERY: Duration = Duration::from_secs(2);

pub fn spawn(engine: Arc<Engine>) {
    thread::Builder::new()
        .name("poller".into())
        .spawn(move || {
            let mut system = match System::new() {
                Ok(system) => system,
                Err(err) => {
                    eprintln!("gitAutomator: can't read the process list, no Sessions will be seen: {err}");
                    return;
                }
            };
            loop {
                engine.snapshot(&running_programs(&mut system));
                thread::sleep(EVERY);
            }
        })
        .expect("the poller thread starts");
}

/// The names of the programs running now: each process's name and its
/// executable's file name, which differ for some macOS apps.
pub fn running_programs(system: &mut System) -> Vec<String> {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let mut names = BTreeSet::new();
    for process in system.processes().values() {
        names.insert(process.name().to_string_lossy().into_owned());
        if let Some(file) = process.exe().and_then(|exe| exe.file_name()) {
            names.insert(file.to_string_lossy().into_owned());
        }
    }
    names.into_iter().filter(|n| !n.is_empty()).collect()
}
