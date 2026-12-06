use super::*;
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
fn source(root: &Path) -> std::path::PathBuf {
    let source = root.join("source");
    fs::create_dir_all(source.join("assets/icons/hicolor/16x16/apps")).unwrap();
    for name in [
        "route-switcher",
        "route-switcher-netns",
        "route-switcher-install",
    ] {
        fs::write(source.join(name), format!("verified {name}")).unwrap();
    }
    for size in [16, 24, 32, 48, 64, 96, 128, 256, 512, 1024] {
        let dir = source.join(format!("assets/icons/hicolor/{size}x{size}/apps"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("local.routeswitcher.App.png"), b"icon").unwrap();
    }
    source
}
#[test]
fn full_stage_contains_native_binaries_and_repeatable_policy() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    install(&source, &dest, false).unwrap();
    install(&source, &dest, false).unwrap();
    assert_eq!(
        fs::read(dest.join("opt/route-switcher/route-switcher")).unwrap(),
        b"verified route-switcher"
    );
    let helper = dest.join("usr/local/libexec/route-switcher-netns");
    assert_eq!(
        fs::read(&helper).unwrap(),
        fs::read(dest.join("opt/route-switcher/route-switcher-netns")).unwrap()
    );
    assert_eq!(
        helper.metadata().unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(
        fs::read_to_string(dest.join("usr/share/applications/local.routeswitcher.App.desktop"))
            .unwrap()
            .contains("Exec=/opt/route-switcher/route-switcher\n")
    );
    assert_eq!(
        fs::read_to_string(dest.join("usr/share/polkit-1/actions/local.routeswitcher.policy"))
            .unwrap(),
        super::POLICY
    );
    assert!(!dest.join("opt/route-switcher/app.py").exists());
}
#[test]
fn symlink_destination_does_not_write_outside_stage() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let dest = temp.path().join("stage");
    let outside = temp.path().join("outside");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&outside).unwrap();
    symlink(&outside, dest.join("opt")).unwrap();
    assert!(install(&source, &dest, false).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}
#[test]
fn symlink_source_binary_is_rejected_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    fs::remove_file(source.join("route-switcher-netns")).unwrap();
    symlink(
        source.join("route-switcher"),
        source.join("route-switcher-netns"),
    )
    .unwrap();
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    assert!(install(&source, &dest, false).is_err());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}
#[test]
fn helper_only_leaves_desktop_install_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    install(&source, &dest, true).unwrap();
    assert!(dest.join("usr/local/libexec/route-switcher-netns").exists());
    assert!(!dest.join("opt").exists());
}

#[test]
fn rejects_intermediate_source_link() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    fs::create_dir(&real).unwrap();
    source(&real);
    symlink(&real, temp.path().join("alias")).unwrap();
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    assert!(install(&temp.path().join("alias/source"), &dest, true).is_err());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}

#[test]
fn rejects_intermediate_icon_link() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    fs::rename(source.join("assets"), temp.path().join("elsewhere")).unwrap();
    symlink(temp.path().join("elsewhere"), source.join("assets")).unwrap();
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    assert!(install(&source, &dest, false).is_err());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}

#[test]
fn later_invalid_target_preserves_previous_helper_and_policy() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let dest = temp.path().join("stage");
    let helper = dest.join("usr/local/libexec/route-switcher-netns");
    let policy = dest.join("usr/share/polkit-1/actions/local.routeswitcher.policy");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::create_dir_all(policy.parent().unwrap()).unwrap();
    fs::write(&helper, b"old helper").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o711)).unwrap();
    let old_policy = temp.path().join("old policy");
    fs::write(&old_policy, b"old policy").unwrap();
    symlink(&old_policy, &policy).unwrap();
    assert!(install(&source, &dest, true).is_err());
    assert_eq!(fs::read(helper.clone()).unwrap(), b"old helper");
    assert_eq!(
        helper.metadata().unwrap().permissions().mode() & 0o777,
        0o711
    );
    assert_eq!(fs::read(policy).unwrap(), b"old policy");
}

#[test]
fn requires_release_icons_even_if_foreign_icon_exists() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let icon_dir = source.join("assets/icons/hicolor/16x16/apps");
    fs::rename(
        icon_dir.join("local.routeswitcher.App.png"),
        icon_dir.join("foreign.png"),
    )
    .unwrap();
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    assert!(install(&source, &dest, false).is_err());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}

#[test]
fn publishes_only_release_icon_paths() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let tree = source.join("assets/icons/hicolor");
    fs::write(tree.join("16x16/apps/foreign.png"), b"foreign").unwrap();
    fs::create_dir_all(tree.join("16x16/actions")).unwrap();
    fs::write(
        tree.join("16x16/actions/local.routeswitcher.App.png"),
        b"foreign",
    )
    .unwrap();
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    install(&source, &dest, false).unwrap();
    for dir in [
        "usr/share/icons/hicolor",
        "opt/route-switcher/assets/icons/hicolor",
    ] {
        assert!(!dest.join(dir).join("16x16/apps/foreign.png").exists());
        assert!(
            !dest
                .join(dir)
                .join("16x16/actions/local.routeswitcher.App.png")
                .exists()
        );
        assert_eq!(
            fs::read(
                dest.join(dir)
                    .join("16x16/apps/local.routeswitcher.App.png")
            )
            .unwrap(),
            b"icon"
        );
    }
}

#[test]
fn fifo_source_returns_without_writer() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let fifo = source.join("route-switcher-netns");
    fs::remove_file(&fifo).unwrap();
    let path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let dest = temp.path().join("stage");
    fs::create_dir(&dest).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(install(&source, &dest, true));
    });
    let outcome = rx.recv_timeout(Duration::from_secs(2));
    if outcome.is_err() {
        // Release the old implementation's blocked reader before ending this test.
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo);
    }
    assert!(outcome.expect("FIFO reader blocked").is_err());
}

#[test]
fn creates_missing_stage_via_validated_ancestry() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let dest = temp.path().join("missing/stage");
    install(&source, &dest, true).unwrap();
    assert!(
        dest.join("usr/local/libexec/route-switcher-netns")
            .is_file()
    );
}

#[test]
fn rejects_intermediate_destination_link() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let outside = temp.path().join("outside");
    fs::create_dir_all(outside.join("stage")).unwrap();
    symlink(&outside, temp.path().join("alias")).unwrap();
    assert!(install(&source, &temp.path().join("alias/stage"), true).is_err());
    assert_eq!(fs::read_dir(outside.join("stage")).unwrap().count(), 0);
}

#[test]
fn existing_temporary_file_survives_collision() {
    let dir = tempfile::tempdir().unwrap();
    let collision = dir.path().join("reserved.new");
    fs::write(&collision, b"keep").unwrap();
    let parent = Rc::new(Directory::open_path(dir.path(), false, false).unwrap());
    assert!(Temporary::create(&parent, c"reserved.new".into()).is_err());
    assert_eq!(fs::read(collision).unwrap(), b"keep");
}

#[test]
fn elevated_stage_requires_trusted_ancestors_and_final_directory() {
    assert!(trusted_directory(0, 0o755, false));
    assert!(!trusted_directory(1000, 0o755, false));
    assert!(!trusted_directory(0, 0o775, false));
    assert!(!trusted_directory(0, 0o777, true));
    assert!(!trusted_directory(1000, 0o1777, true));
    assert!(trusted_directory(0, 0o1777, true)); // traversing a system temporary directory
    assert!(!trusted_directory(0, 0o1777, false)); // stage itself or other ancestor
}

#[test]
fn later_commit_failure_restores_old_mode_bytes_and_removes_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = Directory::open_path(dir.path(), false, false).unwrap();
    fs::write(dir.path().join("existing"), b"before").unwrap();
    fs::set_permissions(
        dir.path().join("existing"),
        fs::Permissions::from_mode(0o711),
    )
    .unwrap();
    let files = ["existing", "new", "last"].map(|name| Artifact::new(name, &b"after"[..], 0o644));
    let pending = stage(&root, &files, false).unwrap();
    // A real late rename failure, after the first two have succeeded.
    fs::create_dir(dir.path().join("last")).unwrap();
    assert!(commit(pending).is_err());
    assert_eq!(fs::read(dir.path().join("existing")).unwrap(), b"before");
    assert_eq!(
        dir.path()
            .join("existing")
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o711
    );
    assert!(!dir.path().join("new").exists());
    assert!(dir.path().join("last").is_dir());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn oversized_binary_is_rejected_before_stage_creation() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    fs::File::create(source.join("route-switcher-netns"))
        .unwrap()
        .set_len(129 * 1024 * 1024)
        .unwrap();
    let dest = temp.path().join("absent");
    assert!(install(&source, &dest, true).is_err());
    assert!(!dest.exists());
}

#[test]
fn rejects_untrusted_start_before_first_mkdir() {
    let temp = tempfile::tempdir().unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o777)).unwrap();
    let start = Directory::open_path(temp.path(), false, false).unwrap();
    assert!(start.walk(Path::new("first"), true, true).is_err());
    assert!(!temp.path().join("first").exists());
}

#[test]
fn public_directory_lock_cannot_block_installation() {
    use std::os::fd::AsRawFd;
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let stage = temp.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let public = File::open(&stage).unwrap();
    assert_eq!(
        unsafe { libc::flock(public.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    install(&source, &stage, true).unwrap();
}

#[test]
fn private_lock_serializes_installers_and_survives_unlock() {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let stage = temp.path().join("stage");
    install(&source, &stage, true).unwrap();
    let lock = stage.join("run/route-switcher-install.lock");
    let file = File::open(&lock).unwrap();
    let metadata = file.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
    assert_eq!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let helper = stage.join("usr/local/libexec/route-switcher-netns");
    fs::write(&helper, b"keep until unlocked").unwrap();
    assert!(install(&source, &stage, true).is_err());
    assert_eq!(fs::read(&helper).unwrap(), b"keep until unlocked");
    drop(file);
    install(&source, &stage, true).unwrap();
    assert_eq!(fs::metadata(lock).unwrap().ino(), metadata.ino());
    assert_eq!(fs::read(helper).unwrap(), b"verified route-switcher-netns");
}

#[test]
fn refuses_unsafe_existing_lock_objects() {
    let temp = tempfile::tempdir().unwrap();
    let source = source(temp.path());
    let stage = temp.path().join("stage");
    let runtime = stage.join("run");
    fs::create_dir_all(&runtime).unwrap();
    let lock = runtime.join("route-switcher-install.lock");
    let target = temp.path().join("external");
    fs::write(&target, b"keep").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &lock).unwrap();
    assert!(install(&source, &stage, true).is_err());
    fs::remove_file(&lock).unwrap();
    fs::hard_link(&target, &lock).unwrap();
    assert!(install(&source, &stage, true).is_err());
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    assert!(install(&source, &stage, true).is_err());
    fs::remove_dir(&lock).unwrap();
    fs::write(&lock, b"public").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(install(&source, &stage, true).is_err());
    assert_eq!(fs::read(&lock).unwrap(), b"public");
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    assert!(!stage.join("usr").exists());
}

#[test]
fn existing_lock_must_belong_to_expected_installer_owner() {
    let temp = tempfile::tempdir().unwrap();
    let dir = Directory::open_path(temp.path(), false, false).unwrap();
    let uid = unsafe { libc::geteuid() };
    drop(dir.private_lock(uid).unwrap());
    assert!(dir.private_lock(uid.wrapping_add(1)).is_err());
}
