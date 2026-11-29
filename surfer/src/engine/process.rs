use super::{
    Session,
    readout::{self, Answer},
};
use std::env;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const MAX_ANSWER: u64 = 2 * 1024 * 1024;
const CHECK_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone)]
pub(super) struct Transport {
    path: PathBuf,
    stopping: Arc<AtomicBool>,
}

impl Transport {
    pub(super) fn resolve(explicit: Option<&Path>) -> Result<Self, String> {
        let setting = explicit.map(Path::to_path_buf).or_else(|| {
            env::var_os("SURF_AGENT")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        let path = if let Some(setting) = setting {
            resolve_program(&setting).ok_or("The configured Surf engine is not executable.")?
        } else {
            let installed = env::var_os("XDG_DATA_HOME")
                .filter(|root| !root.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
                });
            let adjacent = env::current_exe().ok().and_then(|exe| {
                exe.parent()
                    .map(|parent| parent.join("engine/bin/surf-agent"))
            });
            adjacent
                .into_iter()
                .chain(installed.map(|root| root.join("surfer/engine/bin/surf-agent")))
                .find_map(executable)
                .or_else(|| resolve_program(Path::new("surf-agent")))
                .ok_or("Surf engine not found. Install it or choose surf-agent with --engine.")?
        };
        Ok(Self {
            path,
            stopping: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    pub(super) fn call(
        &self,
        words: &[&str],
        session: Option<&Session>,
        input: Option<&[u8]>,
        timeout: Duration,
        interruptible: bool,
    ) -> Result<Answer, String> {
        if interruptible && self.is_stopping() {
            return Err("The Surf window is closing.".into());
        }
        if env::var_os("XDG_RUNTIME_DIR").is_none_or(|dir| dir.is_empty()) {
            return Err("Set XDG_RUNTIME_DIR to your desktop runtime directory.".into());
        }
        let deadline = Instant::now() + timeout;
        let mut command = Command::new(&self.path);
        command
            .args(words)
            .env_remove("SURF_SESSION")
            .env_remove("SURF_TOKEN")
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(session) = session {
            // Surf's client accepts both through its local process environment and removes
            // both before it starts the daemon. Neither can appear in arguments or logs.
            command
                .env("SURF_SESSION", &session.id)
                .env("SURF_TOKEN", &session.token);
        }
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = command
            .spawn()
            .map_err(|error| format!("Cannot start the Surf engine ({}).", error.kind()))?;
        let mut output = child
            .stdout
            .take()
            .expect("stdout was piped")
            .take(MAX_ANSWER + 1);
        if let Some(input) = input {
            let mut writer = child.stdin.take().expect("stdin was piped");
            let input = input.to_vec();
            if thread::Builder::new()
                .spawn(move || writer.write_all(&input))
                .is_err()
            {
                terminate(&mut child);
                return Err("Cannot send a value to Surf.".into());
            }
        }
        let (sender, reader) = mpsc::sync_channel(1);
        if thread::Builder::new()
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = output.read_to_end(&mut bytes).map(|_| bytes);
                let _ = sender.send(result);
            })
            .is_err()
        {
            terminate(&mut child);
            return Err("Cannot read a response from Surf.".into());
        }
        let status = loop {
            if (interruptible && self.is_stopping()) || Instant::now() >= deadline {
                terminate(&mut child);
                return Err("Surf stopped waiting for this action.".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(CHECK_INTERVAL),
                Err(_) => {
                    terminate(&mut child);
                    return Err("Cannot check the Surf engine process.".into());
                }
            }
        };
        let bytes = reader
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "Surf did not finish its response.")?
            .map_err(|_| "Cannot read the Surf response.")?;
        if bytes.len() as u64 > MAX_ANSWER {
            return Err("The Surf response exceeded 2 MiB.".into());
        }
        if bytes.is_empty() {
            return Err(match status.code() {
                Some(code) => format!("Surf returned no response (exit {code})."),
                None => "The Surf engine exited before responding.".into(),
            });
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| "Surf returned invalid UTF-8.")?;
        let answer = readout::parse(text).ok_or("Surf returned an invalid session response.")?;
        if let Some(session) = session
            && answer.id != session.id
        {
            return Err("Surf returned a response for a different session.".into());
        }
        Ok(answer)
    }
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn resolve_program(path: &Path) -> Option<PathBuf> {
    if path.is_absolute() || path.components().count() > 1 {
        return executable(path);
    }
    env::var_os("PATH")
        .into_iter()
        .flat_map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .find_map(|directory| executable(directory.join(path)))
}

fn executable(path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref().canonicalize().ok()?;
    let info = path.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(path)
}
