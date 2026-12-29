//! Route Switcher's unprivileged service. All network commands use separate argv entries.
mod apps;
mod backend;
pub mod decky;
mod network;
mod profiles;
mod split;

pub use apps::desktop_command;
pub use backend::Failover;
pub use network::{demo_snapshot, verify_ipv4_egress};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

pub const POLICY: &str = include_str!("../../../resources/local.routeswitcher.policy");
type Outcome<T> = Result<T, String>;
type Runner = dyn Fn(&str, &[&str]) -> Outcome<String> + Send + Sync;
const MAX_OUTPUT: usize = 1024 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
}
impl Paths {
    pub fn with_home(home: PathBuf) -> Self {
        Self {
            config: home.join(".config/route-switcher"),
            state: home.join(".local/state/route-switcher"),
        }
    }
}

#[derive(Clone)]
pub struct Service {
    pub paths: Paths,
    runner: Arc<Runner>,
}
struct MutationGuard(File);
impl Drop for MutationGuard {
    fn drop(&mut self) {
        // Explicit unlock also releases a transient forked copy before exec closes its descriptors.
        let _ = self.0.unlock();
    }
}
impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}
impl Service {
    pub fn new() -> Self {
        Self::with_home(std::env::home_dir().expect("No home directory for this user"))
    }
    pub fn with_home(home: PathBuf) -> Self {
        Self {
            paths: Paths::with_home(home),
            runner: Arc::new(run),
        }
    }
    fn command(&self, program: &str, argv: &[&str]) -> Outcome<String> {
        (self.runner)(program, argv)
    }
    fn nm(&self, args: &[&str]) -> Outcome<String> {
        let mut argv = vec!["--wait", "20"];
        argv.extend_from_slice(args);
        self.command("nmcli", &argv)
    }
    fn lock(&self) -> Outcome<MutationGuard> {
        fs::create_dir_all(&self.paths.state).map_err(err)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.paths.state.join("mutation.lock"))
            .map_err(err)?;
        file.try_lock().map_err(|e| {
            format!("Cannot change settings while another operation holds the lock: {e}")
        })?;
        Ok(MutationGuard(file))
    }
    fn saved_mode(&self) -> Outcome<String> {
        let value = read_json(
            &self.paths.state.join("preference.json"),
            json!({"mode":"system"}),
        )?;
        value["mode"]
            .as_str()
            .filter(|s| matches!(*s, "system" | "wifi" | "ethernet" | "balance"))
            .map(str::to_owned)
            .ok_or_else(|| "Invalid saved routing preference.".into())
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn open_regular(path: &Path, limit: u64, flags: i32) -> io::Result<(File, u64)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | flags)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(io::Error::other(format!(
            "Expected a regular file of at most {limit} bytes"
        )));
    }
    Ok((file, meta.len()))
}
fn read_regular(path: &Path, limit: u64, flags: i32) -> io::Result<Vec<u8>> {
    let (file, _) = open_regular(path, limit, flags)?;
    let mut buffer = Vec::new();
    file.take(limit + 1).read_to_end(&mut buffer)?;
    if buffer.len() as u64 > limit {
        return Err(io::Error::other("File grew beyond the size limit"));
    }
    Ok(buffer)
}
fn read_json(path: &Path, default: Value) -> Outcome<Value> {
    let buffer = match read_regular(path, MAX_OUTPUT as u64, 0) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(default),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_slice(&buffer).map_err(|e| format!("Invalid JSON in {}: {e}", path.display()))
}
// A staged file lives alongside its destination, making publication a single rename.
struct StagedFile(PathBuf);
impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn stage_bytes(path: &Path, bytes: &[u8]) -> Outcome<StagedFile> {
    let dir = path.parent().ok_or("Missing destination directory")?;
    fs::create_dir_all(dir).map_err(err)?;
    if bytes.len() > MAX_OUTPUT {
        return Err("Settings exceed the size limit".into());
    }
    loop {
        let tmp = dir.join(format!(
            ".route-switcher-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
        {
            Ok(mut file) => {
                let staged = StagedFile(tmp);
                file.write_all(bytes).map_err(err)?;
                file.sync_all().map_err(err)?;
                return Ok(staged);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(err(e)),
        }
    }
}
fn sync_parent(path: &Path) -> Outcome<()> {
    File::open(path.parent().ok_or("Missing settings directory")?)
        .and_then(|d| d.sync_all())
        .map_err(err)
}
fn write_json(path: &Path, value: &Value) -> Outcome<()> {
    let next = stage_bytes(path, &serde_json::to_vec(value).map_err(err)?)?;
    fs::rename(&next.0, path).map_err(err)?;
    sync_parent(path)
}

struct StagedSetting {
    path: PathBuf,
    next: Option<StagedFile>,
    previous: Option<StagedFile>,
    published: bool,
}
impl StagedSetting {
    fn new(path: PathBuf, value: Option<&Value>) -> Outcome<Self> {
        let previous = match read_regular(&path, MAX_OUTPUT as u64, libc::O_NOFOLLOW) {
            Ok(old) => Some(stage_bytes(&path, &old)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(format!(
                    "Cannot replace settings at {}: {e}",
                    path.display()
                ));
            }
        };
        let next = match value {
            Some(v) => Some(stage_bytes(&path, &serde_json::to_vec(v).map_err(err)?)?),
            None => None,
        };
        Ok(Self {
            path,
            next,
            previous,
            published: false,
        })
    }
    fn publish(&mut self) -> Outcome<()> {
        match &self.next {
            Some(next) => {
                #[cfg(test)]
                contracts::remove_staged_file_on_fault(&self.path, &next.0);
                fs::rename(&next.0, &self.path)
            }
            None if self.previous.is_some() => fs::remove_file(&self.path),
            None => return Ok(()),
        }
        .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.published = true;
        sync_parent(&self.path)
    }
    fn undo(&mut self) -> Outcome<()> {
        let result = match &self.previous {
            Some(old) => fs::rename(&old.0, &self.path),
            None if self.published => fs::remove_file(&self.path),
            None => return Ok(()),
        };
        if let Err(e) = result {
            let mut message = format!("{}: {e}", self.path.display());
            if let Some(mut old) = self.previous.take() {
                message.push_str(&format!(". Previous file retained at {}", old.0.display()));
                old.0.clear(); // detach the retained copy from temporary-file cleanup
            }
            return Err(message);
        }
        sync_parent(&self.path)
    }
    fn commit(files: &mut [Self]) -> Outcome<()> {
        for i in 0..files.len() {
            if let Err(failure) = files[i].publish() {
                let mut errors = vec![failure];
                for file in files[..=i].iter_mut().rev() {
                    // A concurrently replaced or removed destination can also need its old copy.
                    if (file.published || file.previous.is_some() && !file.path.is_file())
                        && let Err(e) = file.undo()
                    {
                        errors.push(format!("Recovery needs attention: {e}"));
                    }
                }
                return Err(errors.join(". "));
            }
        }
        Ok(())
    }
}
fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    // fcntl operates on the borrowed, still-live descriptor and preserves its other flags.
    let fd = fd.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
fn drain(pipe: &mut impl Read, bytes: &mut Vec<u8>) -> Outcome<bool> {
    let mut buf = [0; 8192];
    for _ in 0..16 {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) if n + bytes.len() <= MAX_OUTPUT => bytes.extend_from_slice(&buf[..n]),
            Ok(_) => return Err("Command output exceeded the size limit".into()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(err(e)),
        }
    }
    Ok(false)
}
fn run(program: &str, argv: &[&str]) -> Outcome<String> {
    run_with_timeout(
        program,
        argv,
        Duration::from_secs(if program == "/usr/bin/pkexec" { 90 } else { 40 }),
    )
}
fn run_with_timeout(program: &str, argv: &[&str], timeout: Duration) -> Outcome<String> {
    let mut child = Command::new(program)
        .args(argv)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut reaped = false;
    let result = (|| {
        nonblocking(&stdout).map_err(err)?;
        nonblocking(&stderr).map_err(err)?;
        let deadline = Instant::now() + timeout;
        let (mut output, mut errors) = (Vec::new(), Vec::new());
        loop {
            let complete_out = drain(&mut stdout, &mut output)?;
            let complete_err = drain(&mut stderr, &mut errors)?;
            if complete_out
                && complete_err
                && let Some(status) = child.try_wait().map_err(err)?
            {
                reaped = true;
                let out = String::from_utf8_lossy(&output).trim_end().to_owned();
                if status.success() {
                    return Ok(out);
                }
                let stderr = String::from_utf8_lossy(&errors);
                let msg = if stderr.trim().is_empty() {
                    out.as_str()
                } else {
                    stderr.trim()
                };
                return Err(format!("{program} exited with {status}: {msg}"));
            }
            if Instant::now() >= deadline {
                return Err(format!("{program} timed out"));
            }
            thread::sleep(Duration::from_millis(8));
        }
    })();
    if !reaped {
        // Child is still unreaped and owns the process group ID.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        // An authorized pkexec child can have changed UID. Avoid waiting beyond the deadline.
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
    result
}

#[cfg(test)]
#[path = "../tests/unit/contracts.rs"]
mod contracts;

pub mod helper;
