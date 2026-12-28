use super::*;
use crate::network::field;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::process::Child;
use std::time::{SystemTime, UNIX_EPOCH};

const HELPER: &str = "/usr/local/libexec/route-switcher-netns";
const POLICY_PATH: &str = "/usr/share/polkit-1/actions/local.routeswitcher.policy";
const PKEXEC: &str = "/usr/bin/pkexec";
const LOG_LIMIT: u64 = 64 * 1024;

pub fn desktop_command(raw: &str, name: &str, filename: &str) -> Outcome<Vec<String>> {
    let mut argv = Vec::new();
    for token in shell_words::split(raw).map_err(err)? {
        if matches!(
            token.as_str(),
            "%f" | "%F" | "%u" | "%U" | "%i" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m"
        ) {
            continue;
        }
        let mut expanded = String::new();
        let mut chars = token.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => expanded.push('%'),
                Some('c') => expanded.push_str(name),
                Some('k') => expanded.push_str(filename),
                _ => return Err("Unsupported desktop command field code".into()),
            }
        }
        argv.push(expanded);
    }
    valid_argv(&argv)?;
    Ok(argv)
}
fn valid_argv(argv: &[String]) -> Outcome<()> {
    if argv
        .first()
        .is_none_or(|a| a.is_empty() || a.starts_with('-'))
    {
        return Err("No valid application command is configured.".into());
    }
    if argv.len() > 4096
        || argv.iter().any(|a| a.contains('\0'))
        || argv.iter().map(|a| a.len() + 1).sum::<usize>() > 128 * 1024
    {
        return Err("Invalid application command arguments.".into());
    }
    Ok(())
}
fn sibling(name: &str) -> Outcome<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?;
    Ok(exe
        .parent()
        .ok_or("Cannot locate the installation directory")?
        .join(name))
}
fn root_file(path: &Path, executable: bool) -> bool {
    path.is_absolute()
        && path.ancestors().enumerate().all(|(i, p)| {
            fs::symlink_metadata(p).is_ok_and(|m| {
                m.uid() == 0
                    && m.mode() & 0o022 == 0
                    && if i == 0 {
                        m.is_file() && (!executable || m.mode() & 0o111 != 0)
                    } else {
                        m.is_dir()
                    }
            })
        })
}
fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    const BINARY_LIMIT: u64 = 128 * 1024 * 1024;
    let (a, len) = open_regular(a, BINARY_LIMIT, libc::O_NOFOLLOW)?;
    let (b, other_len) = open_regular(b, BINARY_LIMIT, libc::O_NOFOLLOW)?;
    if len == 0 || len != other_len {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    let (mut left, mut right) = ([0u8; 16384], [0u8; 16384]);
    let mut left_to_read = len;
    while left_to_read > 0 {
        let n = left_to_read.min(left.len() as u64) as usize;
        a.read_exact(&mut left[..n])?;
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
        left_to_read -= n as u64;
    }
    Ok(a.fill_buf()?.is_empty() && b.fill_buf()?.is_empty())
}
fn release_matches(helper: &Path, bundle: &Path, policy: &Path) -> bool {
    read_regular(policy, POLICY.len() as u64, libc::O_NOFOLLOW)
        .is_ok_and(|b| b == POLICY.as_bytes())
        && same_file(bundle, helper).unwrap_or(false)
}
fn current() -> bool {
    let helper = Path::new(HELPER);
    let policy = Path::new(POLICY_PATH);
    root_file(helper, true)
        && root_file(policy, false)
        && sibling("route-switcher-netns").is_ok_and(|src| release_matches(helper, &src, policy))
}
fn authorization() -> Outcome<()> {
    let status = fs::read_to_string("/proc/self/status")
        .map_err(|_| "Cannot verify this session’s privilege settings.")?;
    match status.lines().find_map(|s|s.strip_prefix("NoNewPrivs:")).map(str::trim){
        Some("0")=>{},
        Some("1")=>return Err("Privilege elevation is restricted in this session. Close the app and launch it from a normal desktop session.".into()),
        _=>return Err("Cannot verify this session’s privilege settings.".into())
    }
    if !Path::new(PKEXEC).is_file() {
        return Err("Install polkit to enable administrator authorization.".into());
    }
    Ok(())
}
pub(crate) fn process_start(pid: u32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields = stat.rsplit_once(')')?.1;
    let mut values = fields.split_ascii_whitespace();
    if matches!(values.next()?, "Z" | "X") {
        return None;
    }
    values.nth(18).map(str::to_owned)
}
pub(crate) fn route_id(id: &str) -> Outcome<()> {
    if id.trim().is_empty() || id.len() > 4096 || id.chars().any(char::is_control) {
        Err("Invalid application identifier.".into())
    } else {
        Ok(())
    }
}
fn launch_log(dir: &Path) -> Outcome<File> {
    fs::create_dir_all(dir).map_err(err)?;
    // Replace the directory entry so an earlier session keeps its own log descriptor.
    let tmp = dir.join(format!(
        ".app-launch-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(err)?;
    if let Err(e) = fs::rename(&tmp, dir.join("app-launch.log")) {
        let _ = fs::remove_file(tmp);
        return Err(err(e));
    }
    Ok(file)
}
fn log_stderr(stderr: impl Read, log: File) {
    let mut log = log;
    let mut stderr = stderr;
    let mut buf = [0; 8192];
    let mut budget = LOG_LIMIT as usize;
    loop {
        match stderr.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let write = n.min(budget);
                if write > 0 {
                    let _ = log.write_all(&buf[..write]);
                    budget -= write;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}
fn await_ready(child: &mut Child, deadline: Instant) -> Outcome<Option<bool>> {
    let mut pipe = child
        .stdout
        .take()
        .ok_or("Helper readiness channel missing")?;
    nonblocking(&pipe).map_err(err)?;
    let mut read = 0;
    let mut line = [0; 6];
    loop {
        match pipe.read(&mut line[read..]) {
            Ok(0) => {
                return Err("The helper closed before confirming an application launch.".into());
            }
            Ok(n) => {
                read += n;
                if !b"READY\n".starts_with(&line[..read]) {
                    return Err("The helper returned an invalid readiness response.".into());
                }
                if read == line.len() {
                    return Ok(read_egress(
                        &mut pipe,
                        deadline.min(Instant::now() + Duration::from_millis(200)),
                    ));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(err(e)),
        }
        if Instant::now() >= deadline {
            return Err("System authorization timed out. Try launching the app again.".into());
        }
        thread::sleep(Duration::from_millis(15));
    }
}
// A legacy READY is sufficient to launch. Only the namespace helper can attest to its egress.
fn read_egress(pipe: &mut impl Read, deadline: Instant) -> Option<bool> {
    let mut buffer = [0; 128];
    let mut used = 0;
    while Instant::now() < deadline && used < buffer.len() {
        match pipe.read(&mut buffer[used..]) {
            Ok(0) => break,
            Ok(n) => {
                used += n;
                if let Some(end) = buffer[..used].iter().position(|&b| b == b'\n') {
                    let report: Value = serde_json::from_slice(&buffer[..end]).ok()?;
                    return report["vpn"].as_bool();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    None
}
impl Service {
    pub(crate) fn rules(&self) -> Outcome<Value> {
        let rules = read_json(&self.paths.config.join("apps.json"), json!({}))?;
        if !rules.as_object().is_some_and(|entries| {
            entries
                .values()
                .all(|route| matches!(route.as_str(), Some("wifi" | "ethernet" | "vpn" | "direct")))
        }) {
            return Err("Invalid application assignments file.".into());
        }
        Ok(rules)
    }
    pub fn try_app_rules(&self) -> Outcome<Value> {
        self.rules()
    }
    pub fn app_rules(&self) -> Value {
        self.rules().unwrap_or_else(|_| json!({}))
    }
    fn save_rule_locked(&self, id: &str, route: &str) -> Outcome<()> {
        route_id(id)?;
        let mut rules = self.rules()?;
        match route {
            "system" => {
                rules.as_object_mut().unwrap().remove(id);
            }
            "wifi" | "ethernet" | "vpn" | "direct" => rules[id] = route.into(),
            _ => return Err("Unknown app route.".into()),
        }
        write_json(&self.paths.config.join("apps.json"), &rules)
    }
    pub fn save_app_rule(&self, id: &str, route: &str) -> Outcome<()> {
        let _lock = self.lock()?;
        self.save_rule_locked(id, route)
    }
    pub fn sessions(&self) -> Value {
        let mut live = Vec::new();
        if let Ok(files) = fs::read_dir(self.paths.state.join("sessions")) {
            for file in files.flatten() {
                let path = file.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let Some(pid) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u32>().ok())
                else {
                    continue;
                };
                if let Ok(rec) = read_json(&path, Value::Null) {
                    if rec["pid"] == pid && process_start(pid).is_some_and(|s| rec["start"] == s) {
                        live.push(rec);
                    } else if let Ok(_lock) = self.lock() {
                        // Another launcher can replace a stale PID record between the read and lock.
                        if read_json(&path, Value::Null).ok().as_ref() == Some(&rec) {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
            }
        }
        live.sort_by_key(|r| r["pid"].as_u64());
        json!(live)
    }
    pub fn helper_status(&self) -> Value {
        let auth = authorization();
        json!({"installed":root_file(Path::new(HELPER),true),"current":current(),
            "authorization_available":auth.is_ok(),"reason":auth.err().unwrap_or_default()})
    }
    pub fn install_helper(&self) -> Outcome<String> {
        authorization()?;
        let _lock = self.lock()?;
        let path = sibling("route-switcher-install")?;
        let dir = path
            .parent()
            .and_then(|p| p.to_str())
            .ok_or("Invalid installer directory")?;
        if !path.is_file() {
            return Err("The native installer is missing from this installation.".into());
        }
        self.command(
            PKEXEC,
            &[
                path.to_str().ok_or("Invalid installer executable path")?,
                "--source",
                dir,
                "--helper-only",
            ],
        )?;
        if !current() {
            return Err(
                "Installation finished but the helper and policy could not be verified.".into(),
            );
        }
        Ok("System helper and authorization policy updated. Ready for per-app routing.".into())
    }
    fn record_session(
        &self,
        id: &str,
        pid: u32,
        start: &str,
        device: &str,
        route: &str,
        vpn: Option<bool>,
    ) -> Outcome<()> {
        let record =
            json!({"app_id":id,"pid":pid,"start":start,"device":device,"route":route,"vpn":vpn});
        write_json(
            &self
                .paths
                .state
                .join("sessions")
                .join(format!("{pid}.json")),
            &record,
        )
    }
    pub fn launch_app(&self, id: &str, argv: Vec<String>, route: &str) -> Outcome<String> {
        route_id(id)?;
        valid_argv(&argv)?;
        if !matches!(route, "wifi" | "ethernet" | "vpn" | "direct") {
            return Err("Choose Wi-Fi, Ethernet, VPN or Bypass VPN for this app.".into());
        }
        authorization()?;
        let _lock = self.lock()?;
        if !current() {
            return Err("Install or update the system helper in Per-app routing first.".into());
        }
        self.rules()?;
        let split = matches!(route, "vpn" | "direct");
        let rows = self.devices()?;
        let mut matching = rows
            .iter()
            .filter(|r| r["type"] == route && r["state"] == "connected" && r["carrier"] != false);
        let device = if split {
            self.egress_device()?
        } else {
            match (matching.next(), matching.next()) {
                (Some(r), None) => field(r, "device").to_owned(),
                _ => {
                    return Err(format!(
                        "Connect exactly one {route} interface before launching this app."
                    ));
                }
            }
        };
        let gui = [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XAUTHORITY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
        ]
        .into_iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k, v)))
        .collect::<std::collections::BTreeMap<_, _>>();
        let deadline = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(err)?
            .as_secs()
            + 85;
        let log = launch_log(&self.paths.state)?;
        let mut cmd = Command::new(PKEXEC);
        cmd.args([
            HELPER,
            "--device",
            &device,
            "--gui-env",
            &serde_json::to_string(&gui).map_err(err)?,
            "--deadline",
            &deadline.to_string(),
        ])
        .args(if split {
            vec!["--egress", route]
        } else {
            vec![]
        })
        .arg("--")
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
        let mut child = cmd.spawn().map_err(err)?;
        let pid = child.id();
        let stderr = child.stderr.take().unwrap();
        let (logged, log_done) = std::sync::mpsc::channel();
        thread::spawn(move || {
            log_stderr(stderr, log);
            let _ = logged.send(());
        });
        let ready = await_ready(&mut child, Instant::now() + Duration::from_secs(90));
        if ready.is_err() {
            // A running native helper handles TERM by cleaning up its namespace.
            // Its own deadline also expires if authorization has not completed.
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
        let identity = process_start(pid);
        thread::spawn(move || {
            let _ = child.wait();
        });
        let vpn = match ready {
            Ok(vpn) => vpn,
            Err(e) => {
                let _ = log_done.recv_timeout(Duration::from_millis(250));
                let mut bytes = Vec::new();
                if let Ok(file) = File::open(self.paths.state.join("app-launch.log")) {
                    let _ = file.take(LOG_LIMIT).read_to_end(&mut bytes);
                }
                let msg = String::from_utf8_lossy(&bytes);
                if !msg.trim().is_empty() {
                    return Err(format!("{e} {}", msg.trim()));
                }
                return Err(e);
            }
        };
        if let Some(start) = identity {
            self.record_session(id, pid, &start, &device, route, vpn)
                .map_err(|e| format!("App launched, but the session could not be recorded: {e}"))?;
        }
        self.save_rule_locked(id, route)
            .map_err(|e| format!("App launched, but the assignment could not be saved: {e}"))?;
        Ok(format!(
            "Launched {id}. Local traffic uses {device} and internet follows the verified route. Close existing instances first. Only processes started by this launcher receive the route."
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_comparison_promptly_rejects_fifo_bundle() {
        crate::contracts::fifo_rejected_without_writer(|path| {
            let other = path.with_extension("regular");
            fs::write(&other, b"helper").unwrap();
            !same_file(path, &other).unwrap_or(false)
        });
    }
    use super::*;
    #[test]
    fn release_comparison_requires_exact_policy_and_helper_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("helper");
        let bundled = dir.path().join("bundle");
        let policy = dir.path().join("policy");
        fs::write(&installed, "version 1\na").unwrap();
        fs::write(&bundled, "version 1\nb").unwrap();
        fs::write(&policy, POLICY).unwrap();
        assert!(!release_matches(&installed, &bundled, &policy));
        fs::write(&bundled, "version 1\na").unwrap();
        assert!(release_matches(&installed, &bundled, &policy));
        fs::write(&policy, POLICY.replace("auth_admin", "auth_self ")).unwrap();
        assert!(!release_matches(&installed, &bundled, &policy));
        assert!(!root_file(&installed, true));
    }
    #[test]
    fn partial_ready_line_expires_and_explicit_confirmation_succeeds() {
        let mut child = Command::new("/usr/bin/sh")
            .args(["-c", "printf RE; exec sleep 1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let error =
            await_ready(&mut child, Instant::now() + Duration::from_millis(70)).unwrap_err();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(error.contains("timed out"));
        let mut child = Command::new("/usr/bin/printf")
            .arg("READY\n")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        await_ready(&mut child, Instant::now() + Duration::from_secs(2)).unwrap();
        child.wait().unwrap();
        let mut child = Command::new("/usr/bin/printf")
            .arg("READY!")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        assert!(await_ready(&mut child, Instant::now() + Duration::from_secs(2)).is_err());
        child.wait().unwrap();
    }
    #[test]
    fn private_tunnel_session_uses_reported_direct_egress_and_legacy_is_unknown() {
        for (frame, expected) in [
            ("READY\n{\"vpn\":false}\n", Some(false)),
            ("READY\n{\"vpn\":true}\n", Some(true)),
            ("READY\n", None),
            ("READY\n{", None),
        ] {
            let mut child = Command::new("/usr/bin/printf")
                .arg("%s")
                .arg(frame)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let egress = await_ready(&mut child, Instant::now() + Duration::from_secs(2)).unwrap();
            child.wait().unwrap();
            let tmp = tempfile::tempdir().unwrap();
            let service = Service::with_home(tmp.path().to_owned());
            let pid = std::process::id();
            service
                .record_session(
                    "test",
                    pid,
                    &process_start(pid).unwrap(),
                    "wlan0",
                    "wifi",
                    egress,
                )
                .unwrap();
            assert_eq!(service.sessions()[0]["vpn"], json!(expected));
            assert_eq!(egress, expected);
        }
    }
    #[test]
    fn later_launch_has_independent_bounded_log() {
        let dir = tempfile::tempdir().unwrap();
        let older = launch_log(dir.path()).unwrap();
        let newer = launch_log(dir.path()).unwrap();
        let log = dir.path().join("app-launch.log");
        log_stderr(&b"first launch"[..], older);
        assert_eq!(fs::read(&log).unwrap(), b"");
        log_stderr(io::repeat(b'x').take(LOG_LIMIT + 100), newer);
        assert_eq!(fs::metadata(log).unwrap().len(), LOG_LIMIT);
    }
}
