//! Read-only official Codex app-server client. No credential or transcript reads.
use super::Snapshot;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn read(dir: &Path) -> Result<Snapshot> {
    read_command(Command::new(executable()), dir, Duration::from_secs(15))
}

fn executable() -> PathBuf {
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|p| p.join("codex"))
                .collect()
        })
        .unwrap_or_default();
    // Finder-launched applications often have a minimal PATH.
    if cfg!(target_os = "macos") {
        candidates.extend(
            [
                "/opt/homebrew/bin/codex",
                "/usr/local/bin/codex",
                "/Applications/Codex.app/Contents/Resources/codex",
            ]
            .map(PathBuf::from),
        );
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| "codex".into())
}

pub struct Worker {
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(dir: PathBuf) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let thread = std::thread::spawn(move || {
            let snapshot = read_inner(
                Command::new(executable()),
                &dir,
                Duration::from_secs(15),
                &stopped,
            )
            .ok();
            if !stopped.load(Ordering::Relaxed) {
                let _ = super::record(&dir, crate::model::Provider::Codex, snapshot);
            }
        });
        Self {
            cancel,
            thread: Some(thread),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Kept injectable so protocol ordering, failures, and timeouts can be tested
/// without starting a real provider or touching a user's account.
pub fn read_command(command: Command, dir: &Path, timeout: Duration) -> Result<Snapshot> {
    read_inner(command, dir, timeout, &AtomicBool::new(false))
}

fn read_inner(
    mut command: Command,
    dir: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Snapshot> {
    let mut child = Process(
        command
            .args(["app-server", "--listen", "stdio://"])
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Codex CLI unavailable")?,
    );
    let mut stdin = child.0.stdin.take().context("Codex stdin unavailable")?;
    let stdout = child.0.stdout.take().context("Codex stdout unavailable")?;
    let (tx, rx) = mpsc::sync_channel(8);
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            // Bound individual messages; do not collect arbitrary stdout.
            match reader
                .by_ref()
                .take(1024 * 1024 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(n) if n > 1024 * 1024 => break,
                _ => {}
            }
            if let Ok(value) = serde_json::from_slice::<Value>(&line)
                && tx.send(value).is_err()
            {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut send = |value: Value| -> Result<()> {
        serde_json::to_writer(&mut stdin, &value)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    };
    send(json!({"method":"initialize","id":1,"params":{
        "clientInfo":{"name":"island_agent_pulse","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }}))?;
    let mut initialized = false;
    let mut limits = None;
    let mut tokens = None;
    while limits.is_none() || tokens.is_none() {
        ensure!(!cancel.load(Ordering::Relaxed), "Codex usage cancelled");
        ensure!(Instant::now() < deadline, "Codex usage request timed out");
        let value = match rx.recv_timeout(
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100)),
        ) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(error) => return Err(error).context("Codex usage disconnected"),
        };
        if value.get("method").is_some() {
            continue;
        }
        match value["id"].as_u64() {
            Some(1) if !initialized => {
                ensure!(value.get("result").is_some(), "Codex initialization failed");
                initialized = true;
                send(json!({"method":"initialized"}))?;
                send(json!({"method":"account/rateLimits/read","id":2}))?;
                send(json!({"method":"account/usage/read","id":3}))?;
            }
            Some(2) if initialized => limits = Some(value.get("result").cloned()),
            Some(3) if initialized => tokens = Some(value.get("result").cloned()),
            _ => {} // No approval, login, reset, thread, or tool requests are issued.
        }
    }
    let limits = limits.flatten();
    let tokens = tokens.flatten();
    if limits.is_none() && tokens.is_none() {
        bail!("Codex usage unavailable");
    }
    Ok(super::codex(
        &limits.unwrap_or(Value::Null),
        &tokens.unwrap_or(Value::Null),
        crate::now_ms(),
    ))
}
