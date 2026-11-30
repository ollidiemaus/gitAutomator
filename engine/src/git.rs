//! The only place that starts git (ADR 0002): the installed `git` command,
//! never waiting for input, stopped after a timeout, its output kept for the log.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Variables that could make git open a password dialog instead of failing.
const PROMPT_VARS: [&str; 3] = ["GIT_ASKPASS", "SSH_ASKPASS", "SSH_ASKPASS_REQUIRE"];

pub(crate) struct GitOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
    /// Set when git could not be run at all, or was stopped.
    pub failure: Option<String>,
}

impl GitOutput {
    /// The last `fatal:` or `error:` line git printed, without that prefix,
    /// skipping the advice git adds after it; else its last meaningful line.
    pub fn short_error(&self) -> String {
        if let Some(failure) = &self.failure {
            return failure.clone();
        }
        let text = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        let lines = || text.lines().rev().map(str::trim);
        for line in lines() {
            for prefix in ["fatal: ", "error: "] {
                if let Some(rest) = line.strip_prefix(prefix) {
                    return rest.to_string();
                }
            }
        }
        lines()
            .find(|line| !line.is_empty() && !line.starts_with("hint:"))
            .map(str::to_string)
            .unwrap_or_else(|| "git failed without saying why".to_string())
    }

    /// git could not take one of its lock files (`index.lock`, a ref's lock),
    /// most likely because another git process is running in the Repository.
    pub fn hit_lock(&self) -> bool {
        let err = &self.stderr;
        (err.contains("Unable to create '") && err.contains(".lock'")) || err.contains("cannot lock ref")
    }
}

pub(crate) struct Git<'a> {
    pub repo: &'a Path,
    pub timeout: Duration,
    /// Everything run, with its output, for the log.
    pub log: String,
}

impl<'a> Git<'a> {
    pub fn new(repo: &'a Path, timeout: Duration) -> Git<'a> {
        Git { repo, timeout, log: String::new() }
    }

    /// Runs `git <args>` in the Repository. Never panics on git failures.
    pub fn run(&mut self, args: &[&str]) -> GitOutput {
        let out = self.spawn(args, false);
        self.record(args, &out);
        out
    }

    /// Like `run`, for commands that talk to the remote: ssh may not ask questions either.
    pub fn run_network(&mut self, args: &[&str]) -> GitOutput {
        let out = self.spawn(args, true);
        self.record(args, &out);
        out
    }

    /// Runs a command whose output is only read, not worth a log entry.
    pub fn query(&mut self, args: &[&str]) -> Option<String> {
        let out = self.spawn(args, false);
        out.success.then(|| out.stdout.trim_end().to_string())
    }

    fn record(&mut self, args: &[&str], out: &GitOutput) {
        self.log.push_str(&format!("$ git {}\n", args.join(" ")));
        for text in [&out.stdout, &out.stderr] {
            let text = text.trim_end();
            if !text.is_empty() {
                self.log.push_str(text);
                self.log.push('\n');
            }
        }
        if let Some(failure) = &out.failure {
            self.log.push_str(&format!("({failure})\n"));
        } else if !out.success {
            self.log.push_str("(failed)\n");
        }
    }

    fn spawn(&mut self, args: &[&str], network: bool) -> GitOutput {
        if !self.repo.is_dir() {
            return failed(format!("the folder {} does not exist", self.repo.display()));
        }
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(self.repo)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for var in PROMPT_VARS {
            cmd.env_remove(var);
        }
        cmd.env("LC_ALL", "C")
            .env("LANG", "C")
            .env("LANGUAGE", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", ":")
            .env("GIT_SEQUENCE_EDITOR", ":")
            .env("GIT_MERGE_AUTOEDIT", "no");
        if network && std::env::var_os("GIT_SSH_COMMAND").is_none() && !self.has_ssh_command() {
            cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        platform::prepare(&mut cmd);

        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return failed("git is not installed, or not on PATH".to_string());
            }
            Err(err) => return failed(format!("git could not be started: {err}")),
        };
        self.wait(child)
    }

    fn has_ssh_command(&mut self) -> bool {
        self.query(&["config", "--get", "core.sshCommand"])
            .is_some_and(|value| !value.is_empty())
    }

    fn wait(&self, mut child: Child) -> GitOutput {
        let stdout = reader(child.stdout.take());
        let stderr = reader(child.stderr.take());
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() >= deadline => {
                    platform::kill(&mut child);
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break None,
            }
        };
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        match status {
            Some(status) => GitOutput { success: status.success(), stdout, stderr, failure: None },
            None => GitOutput {
                success: false,
                stdout,
                stderr,
                failure: Some(format!("git stopped after {} s", self.timeout.as_secs())),
            },
        }
    }
}

fn failed(reason: String) -> GitOutput {
    GitOutput { success: false, stdout: String::new(), stderr: String::new(), failure: Some(reason) }
}

fn reader<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

#[cfg(unix)]
mod platform {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// Its own process group, so a timeout stops ssh and the helpers git started too.
    pub fn prepare(cmd: &mut Command) {
        cmd.process_group(0);
    }

    pub fn kill(child: &mut Child) {
        // SAFETY: plain syscall on the group this child leads.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// No console window flashing up for each git step.
    pub fn prepare(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    /// Stops git and everything it started (git-remote-https, ssh, a credential helper).
    pub fn kill(child: &mut Child) {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = child.kill();
    }
}
