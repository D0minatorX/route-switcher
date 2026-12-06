//! Linux filesystem operations relative to already-open directory descriptors.
use std::{
    env,
    ffi::{CStr, CString, OsStr},
    fs::{File, Permissions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

fn checked(value: libc::c_int) -> io::Result<libc::c_int> {
    if value == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

pub(super) fn component_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(io::Error::other)
}

pub(super) fn trusted_directory(uid: u32, mode: u32, system_tmp_ancestor: bool) -> bool {
    uid == 0 && (mode & 0o022 == 0 || (system_tmp_ancestor && mode & 0o1000 != 0))
}

pub(super) struct Directory {
    handle: File,
    pub path: PathBuf,
}

impl Directory {
    pub fn open_path(path: &Path, create: bool, elevated_destination: bool) -> io::Result<Self> {
        if path.as_os_str().is_empty() {
            return Err(io::Error::other("Empty directory path"));
        }
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            env::current_dir()?.join(path)
        };
        let root = Self {
            handle: File::open("/")?,
            path: PathBuf::from("/"),
        };
        root.walk(&absolute, create, elevated_destination)
    }

    pub fn walk(&self, path: &Path, create: bool, elevated_destination: bool) -> io::Result<Self> {
        if elevated_destination {
            self.check_trust(false)?;
        }
        let mut current = Self {
            handle: self.handle.try_clone()?,
            path: self.path.clone(),
        };
        let mut components = path.components().peekable();
        while let Some(part) = components.next() {
            let name = match part {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(name) => name,
                Component::ParentDir => OsStr::new(".."),
                Component::Prefix(_) => return Err(io::Error::other("Invalid path prefix")),
            };
            let child_path = if part == Component::ParentDir {
                current.path.parent().unwrap_or(Path::new("/")).to_owned()
            } else {
                current.path.join(name)
            };
            let child_name = component_name(name)?;
            let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_RDONLY;
            let (handle, created) = match current.open_file(&child_name, flags, 0) {
                Err(e)
                    if create
                        && e.kind() == io::ErrorKind::NotFound
                        && part != Component::ParentDir =>
                {
                    let created = match checked(unsafe {
                        libc::mkdirat(current.handle.as_raw_fd(), child_name.as_ptr(), 0o755)
                    }) {
                        Ok(_) => true,
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                        Err(e) => {
                            return Err(io::Error::other(format!(
                                "mkdir {}: {e}",
                                child_path.display()
                            )));
                        }
                    };
                    (current.open_file(&child_name, flags, 0)?, created)
                }
                Ok(file) => (file, false),
                Err(e) => {
                    return Err(io::Error::other(format!(
                        "open {}: {e}",
                        child_path.display()
                    )));
                }
            };
            let child = Self {
                handle,
                path: child_path,
            };
            if elevated_destination {
                let allow_sticky = components.peek().is_some()
                    && (child.path == Path::new("/tmp") || child.path == Path::new("/var/tmp"));
                child.check_trust(allow_sticky)?;
            }
            if created {
                child
                    .handle
                    .set_permissions(Permissions::from_mode(0o755))?;
                current.sync()?;
            }
            current = child;
        }
        if elevated_destination {
            current.check_trust(false)?;
        }
        Ok(current)
    }

    fn check_trust(&self, allow_sticky: bool) -> io::Result<()> {
        let metadata = self.handle.metadata()?;
        if trusted_directory(metadata.uid(), metadata.mode(), allow_sticky) {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "Untrusted installation directory: {}",
            self.path.display()
        )))
    }

    pub fn is_system_root(&self) -> io::Result<bool> {
        let here = self.handle.metadata()?;
        let root = File::open("/")?.metadata()?;
        Ok(here.dev() == root.dev() && here.ino() == root.ino())
    }

    pub fn private_lock(&self, expected_uid: u32) -> io::Result<File> {
        let name = c"route-switcher-install.lock";
        let flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY;
        let file = match self.open_file(name, flags | libc::O_CREAT | libc::O_EXCL, 0o600) {
            Ok(file) => {
                // A restrictive umask can remove owner permissions on creation.
                file.set_permissions(Permissions::from_mode(0o600))?;
                file
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.open_file(name, flags, 0)?,
            Err(e) => return Err(e),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != expected_uid
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
        {
            return Err(io::Error::other(
                "Expected a private, installer-owned regular lock file",
            ));
        }
        checked(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
        // Closing this descriptor releases the lock. Keep the inode for subsequent users.
        Ok(file)
    }

    pub fn sync(&self) -> io::Result<()> {
        self.handle.sync_all()
    }

    pub fn open_file(&self, name: &CStr, flags: i32, mode: libc::mode_t) -> io::Result<File> {
        let fd = checked(unsafe {
            libc::openat(
                self.handle.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC,
                mode,
            )
        })?;
        // openat returned a new descriptor, now owned exclusively by File.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub fn has_regular_target(&self, name: &CStr) -> io::Result<bool> {
        // O_PATH avoids opening devices or blocking on pipes. With O_NOFOLLOW,
        // a symlink is opened as the link itself and rejected by the type check.
        match self.open_file(name, libc::O_PATH | libc::O_NOFOLLOW, 0) {
            Ok(file) if file.metadata()?.is_file() => Ok(true),
            Ok(_) => Err(io::Error::other("Existing target is not a regular file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn rename(&self, from: &CStr, to: &CStr, flags: u32) -> io::Result<()> {
        let parent = self.handle.as_raw_fd();
        checked(unsafe { libc::renameat2(parent, from.as_ptr(), parent, to.as_ptr(), flags) })
            .map(|_| ())
    }

    pub fn unlink(&self, name: &CStr) -> io::Result<()> {
        checked(unsafe { libc::unlinkat(self.handle.as_raw_fd(), name.as_ptr(), 0) }).map(|_| ())
    }
}
