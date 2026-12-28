#[path = "directory.rs"]
mod directory;
#[cfg(test)]
use directory::trusted_directory;
use directory::{Directory, component_name};

use std::{
    ffi::CString,
    fs::{File, Permissions},
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

pub const POLICY: &str = include_str!("../../../resources/local.routeswitcher.policy");
const DESKTOP: &str = "[Desktop Entry]\nType=Application\nName=Route Switcher\nComment=Manage internet preferences, VPN-aware app routing and LAN connections\nExec=/opt/route-switcher/route-switcher\nTryExec=/opt/route-switcher/route-switcher\nIcon=local.routeswitcher.App\nTerminal=false\nCategories=Network;Settings;\nStartupNotify=true\nStartupWMClass=local.routeswitcher.App\n";
const BINARY_LIMIT: u64 = 128 * 1024 * 1024;
const ICON_LIMIT: u64 = 8 * 1024 * 1024;
const ICON_SIZES: [u16; 10] = [16, 24, 32, 48, 64, 96, 128, 256, 512, 1024];
const DECKY_FILES: [&str; 10] = [
    "plugin.json",
    "main.py",
    "package.json",
    "dist/index.js",
    "py_modules/rs_bridge.py",
    "py_modules/rs_net.py",
    "py_modules/rs_split.py",
    "py_modules/rs_mix.py",
    "py_modules/rs_store.py",
    "py_modules/rs_update.py",
];
static SERIAL: AtomicU64 = AtomicU64::new(0);

fn read_regular(source: &Directory, relative: &Path, limit: u64) -> io::Result<Rc<[u8]>> {
    let path = source.path.join(relative);
    let parent = source.walk(relative.parent().unwrap(), false, false)?;
    let name = component_name(relative.file_name().unwrap())?;
    let file = parent
        .open_file(
            &name,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0,
        )
        .map_err(|e| io::Error::other(format!("open {}: {e}", path.display())))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::other(format!(
            "Expected a regular file of at most {limit} bytes: {}",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(format!(
            "File exceeds size limit: {}",
            path.display()
        )));
    }
    Ok(bytes.into())
}

struct Artifact {
    path: PathBuf,
    bytes: Rc<[u8]>,
    mode: u32,
}

impl Artifact {
    fn new(path: impl Into<PathBuf>, bytes: impl Into<Rc<[u8]>>, mode: u32) -> Self {
        Self {
            path: path.into(),
            bytes: bytes.into(),
            mode,
        }
    }
}

fn prepare(source: &Directory, helper_only: bool) -> io::Result<Vec<Artifact>> {
    let helper = read_regular(source, Path::new("route-switcher-netns"), BINARY_LIMIT)?;
    let mut outputs = Vec::new();
    if !helper_only {
        let bundle = Path::new("opt/route-switcher");
        for name in ["route-switcher", "route-switcher-install"] {
            outputs.push(Artifact::new(
                bundle.join(name),
                read_regular(source, Path::new(name), BINARY_LIMIT)?,
                0o755,
            ));
        }
        outputs.push(Artifact::new(
            bundle.join("route-switcher-netns"),
            helper.clone(),
            0o755,
        ));
        for size in ICON_SIZES {
            let icon = PathBuf::from(format!("{size}x{size}/apps/local.routeswitcher.App.png"));
            let rel = Path::new("assets/icons/hicolor").join(&icon);
            let bytes = read_regular(source, &rel, ICON_LIMIT)?;
            outputs.push(Artifact::new(bundle.join(rel), bytes.clone(), 0o644));
            outputs.push(Artifact::new(
                Path::new("usr/share/icons/hicolor").join(icon),
                bytes,
                0o644,
            ));
        }
        // Optional Decky plugin payload; portable bundles without it still install.
        let decky = source.path.join("decky-plugin/plugin.json").is_file();
        for name in DECKY_FILES.iter().filter(|_| decky) {
            let rel = Path::new("decky-plugin").join(name);
            let bytes = read_regular(source, &rel, ICON_LIMIT)?;
            outputs.push(Artifact::new(bundle.join(rel), bytes, 0o644));
        }
        outputs.push(Artifact::new(
            "usr/share/applications/local.routeswitcher.App.desktop",
            DESKTOP.as_bytes(),
            0o644,
        ));
    }
    outputs.push(Artifact::new(
        "usr/local/libexec/route-switcher-netns",
        helper,
        0o755,
    ));
    outputs.push(Artifact::new(
        "usr/share/polkit-1/actions/local.routeswitcher.policy",
        POLICY.as_bytes(),
        0o644,
    ));
    Ok(outputs)
}

struct Temporary {
    parent: Rc<Directory>,
    name: CString,
    remove_on_drop: bool,
}

impl Temporary {
    fn create(parent: &Rc<Directory>, name: CString) -> io::Result<(Self, File)> {
        let file = parent.open_file(
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            0o600,
        )?;
        Ok((
            Self {
                parent: parent.clone(),
                name,
                remove_on_drop: true,
            },
            file,
        ))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = self.parent.unlink(&self.name);
        }
    }
}

struct Pending {
    temp: Temporary,
    target: CString,
    replaces_old: bool,
}

impl Pending {
    fn rename(&self, flags: u32) -> io::Result<()> {
        self.temp
            .parent
            .rename(&self.temp.name, &self.target, flags)
    }

    fn publish(&mut self) -> io::Result<()> {
        if self.replaces_old {
            // The previous inode remains at the private temporary name until commit.
            self.rename(libc::RENAME_EXCHANGE)?;
        } else {
            self.rename(libc::RENAME_NOREPLACE)?;
            self.temp.remove_on_drop = false;
        }
        Ok(())
    }

    fn rollback(&mut self) -> io::Result<()> {
        if self.replaces_old {
            if let Err(e) = self.rename(libc::RENAME_EXCHANGE) {
                // Preserve the original inode for recovery if the filesystem fails.
                self.temp.remove_on_drop = false;
                return Err(io::Error::other(format!(
                    "Original retained at {}/{}: {e}",
                    self.temp.parent.path.display(),
                    self.temp.name.to_string_lossy()
                )));
            }
        } else {
            self.temp.parent.unlink(&self.target)?;
        }
        self.temp.parent.sync()
    }
}

fn stage(root: &Directory, outputs: &[Artifact], elevated: bool) -> io::Result<Vec<Pending>> {
    let mut pending = Vec::new();
    for output in outputs {
        let parent = Rc::new(root.walk(output.path.parent().unwrap(), true, elevated)?);
        let target = component_name(output.path.file_name().unwrap())?;
        let existed = parent.has_regular_target(&target).map_err(|e| {
            io::Error::other(format!("{}: {e}", root.path.join(&output.path).display()))
        })?;
        let name = CString::new(format!(
            ".route-switcher-{}-{}.new",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ))
        .unwrap();
        let (temp, mut file) = Temporary::create(&parent, name)?;
        file.write_all(&output.bytes)?;
        file.set_permissions(Permissions::from_mode(output.mode))?;
        file.sync_all()?;
        pending.push(Pending {
            temp,
            target,
            replaces_old: existed,
        });
    }
    Ok(pending)
}

fn commit(mut files: Vec<Pending>) -> io::Result<()> {
    let mut count = 0;
    for file in &mut files {
        let result = file.publish().and_then(|()| {
            count += 1;
            file.temp.parent.sync()
        });
        if let Err(e) = result {
            let mut message = format!(
                "Publishing {}: {e}",
                file.temp
                    .parent
                    .path
                    .join(OsStr::from_bytes(file.target.to_bytes()))
                    .display()
            );
            for previous in files[..count].iter_mut().rev() {
                if let Err(e) = previous.rollback() {
                    message.push_str(&format!("; rollback failed: {e}"));
                }
            }
            return Err(io::Error::other(message));
        }
    }
    Ok(())
}

use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
fn run_install(source: &Path, root: &Path, helper_only: bool) -> io::Result<()> {
    let uid = unsafe { libc::geteuid() };
    let elevated = uid == 0;
    if root == Path::new("/") && !elevated {
        return Err(io::Error::other(
            "Administrator authorization is required for system installation",
        ));
    }
    let source = Directory::open_path(source, false, false)?;
    let outputs = prepare(&source, helper_only)?;
    let root = Directory::open_path(root, true, elevated)?;
    if !elevated && root.is_system_root()? {
        return Err(io::Error::other(
            "Administrator authorization is required for system installation",
        ));
    }
    let runtime = root.walk(Path::new("run"), true, elevated)?;
    let _lock = runtime.private_lock(uid).map_err(|e| {
        io::Error::other(format!(
            "Cannot lock installation directory {}: {e}",
            root.path.display()
        ))
    })?;
    commit(stage(&root, &outputs, elevated)?)
}

pub fn install(source: &Path, root: &Path, helper_only: bool) -> Result<(), String> {
    run_install(source, root, helper_only).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
