use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::Duration,
};

pub const REPOSITORY: &str = "https://github.com/D0minatorX/route-switcher";
const API: &str = "https://api.github.com/repos/D0minatorX/route-switcher/releases/latest";
const MAX_BINARY: u64 = 64 * 1024 * 1024;
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    url: String,
    digest: String,
    size: u64,
}
fn asset_name() -> String {
    format!("route-switcher-linux-{}", std::env::consts::ARCH)
}
fn parse_release(v: &Value, current: &str) -> Result<Option<Release>, String> {
    if v["draft"] != false || v["prerelease"] != false {
        return Err("The release is not a published stable release.".into());
    }
    let tag = v["tag_name"].as_str().ok_or("Missing release version.")?;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|_| "Invalid release version.")?;
    if !version.pre.is_empty() {
        return Err("Preview releases are not installed automatically.".into());
    }
    if version <= Version::parse(current).map_err(|_| "Invalid installed version.")? {
        return Ok(None);
    }
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"] == asset_name()))
        .ok_or("This release has no compatible Linux app download.")?;
    let url = asset["browser_download_url"]
        .as_str()
        .ok_or("Missing download URL.")?;
    if url != format!("{REPOSITORY}/releases/download/{tag}/{}", asset_name()) {
        return Err("Unexpected release download address.".into());
    }
    let size = asset["size"]
        .as_u64()
        .filter(|s| *s > 0 && *s <= MAX_BINARY)
        .ok_or("Invalid release download size.")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("GitHub has not supplied a valid SHA-256 checksum for this download.")?;
    Ok(Some(Release {
        version: version.to_string(),
        url: url.into(),
        digest: digest.to_ascii_lowercase(),
        size,
    }))
}
fn agent(seconds: u64) -> ureq::Agent {
    static TLS: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    TLS.get_or_init(|| {
        // Ring supports the TLS 1.2/1.3 suites used by GitHub; PQ key exchange is optional.
        #[allow(
            deprecated,
            reason = "Use the supported ring TLS provider without the larger AWS-LC dependency"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    });
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .max_redirects(5)
        .user_agent(concat!("RouteSwitcher/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}
pub fn check() -> Result<Option<Release>, String> {
    check_for(env!("CARGO_PKG_VERSION"))
}
fn check_for(current: &str) -> Result<Option<Release>, String> {
    let mut res = agent(20)
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| format!("Could not check GitHub releases: {e}"))?;
    let bytes = res
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "GitHub returned an invalid release response.")?;
    parse_release(&v, current)
}
fn replace_verified(target: &Path, bytes: &[u8], digest: &str) -> Result<(), String> {
    if format!("{:x}", Sha256::digest(bytes)) != digest {
        return Err(
            "Download checksum verification failed. The installed app was not changed.".into(),
        );
    }
    // Check native ELF architecture before replacing a working app.
    let machine = match std::env::consts::ARCH {
        "x86_64" => 62u16,
        "aarch64" => 183,
        _ => return Err("Unsupported CPU architecture.".into()),
    };
    if bytes.len() < 64
        || &bytes[..4] != b"\x7fELF"
        || bytes[4] != 2
        || bytes[5] != 1
        || u16::from_le_bytes([bytes[18], bytes[19]]) != machine
    {
        return Err("The download is not a compatible Linux executable.".into());
    }
    let meta = std::fs::symlink_metadata(target).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } {
        return Err("This app is managed by the system administrator. Download the full release bundle and use the system installer to update it.".into());
    }
    let parent = target.parent().ok_or("Missing app directory.")?;
    let mut stage = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Cannot update this app directory: {e}"))?;
    stage.write_all(bytes).map_err(|e| e.to_string())?;
    stage
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o755))
        .map_err(|e| e.to_string())?;
    stage.as_file().sync_all().map_err(|e| e.to_string())?;
    stage.persist(target).map_err(|e| e.to_string())?;
    std::fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("App replaced, but directory sync failed: {e}"))?;
    Ok(())
}
fn download(release: &Release) -> Result<Vec<u8>, String> {
    let mut res = agent(180)
        .get(&release.url)
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let bytes = res
        .body_mut()
        .with_config()
        .limit(MAX_BINARY)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 != release.size {
        return Err("Download size does not match the GitHub release.".into());
    }
    Ok(bytes)
}
pub fn install(release: &Release) -> Result<std::path::PathBuf, String> {
    let target = std::env::current_exe().map_err(|e| e.to_string())?;
    validate_running_target(&target)?;
    let bytes = download(release)?;
    replace_verified(&target, &bytes, &release.digest)?;
    Ok(target)
}

fn validate_running_target(target: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(target) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(
            "The app executable was replaced or moved while this window was open. Quit Route Switcher completely and reopen it from Applications before checking for updates again.".into(),
        ),
        Err(e) => Err(format!("Cannot inspect the installed app: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    #[ignore = "requires the published public GitHub release"]
    fn published_release_download_is_verified_and_runs() {
        assert!(check().unwrap().is_none());
        let release = check_for("0.0.0").unwrap().unwrap();
        let bytes = download(&release).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, b"old app").unwrap();
        replace_verified(&target, &bytes, &release.digest).unwrap();
        let result = std::process::Command::new(target)
            .arg("--version")
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains(&release.version));
    }
    #[test]
    fn replaced_running_executable_requests_restart() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app (deleted)");
        let error = validate_running_target(&target).unwrap_err();
        assert!(error.contains("Quit Route Switcher completely"));
        std::fs::write(&target, b"present").unwrap();
        assert!(validate_running_target(&target).is_ok());
    }
    #[test]
    fn accepts_only_newer_stable_release_with_verified_native_asset() {
        let v = json!({"tag_name":"v0.4.0","draft":false,"prerelease":false,"assets":[{"name":asset_name(),"size":100,"digest":format!("sha256:{}", "ab".repeat(32)),"browser_download_url":format!("{REPOSITORY}/releases/download/v0.4.0/{}",asset_name())}]});
        assert!(parse_release(&v, "0.3.1").unwrap().is_some());
        assert!(parse_release(&v, "0.4.0").unwrap().is_none());
        assert!(parse_release(&v, "0.5.0").unwrap().is_none());
        let mut bad = v.clone();
        bad["prerelease"] = json!(true);
        assert!(parse_release(&bad, "0.3.1").is_err());
        bad = v.clone();
        bad["assets"][0]["digest"] = json!(null);
        assert!(parse_release(&bad, "0.3.1").is_err());
        bad = v;
        bad["assets"][0]["browser_download_url"] = json!("https://example.com/app");
        assert!(parse_release(&bad, "0.3.1").is_err());
    }
    #[test]
    fn verified_native_update_is_atomic_and_executable() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, b"original").unwrap();
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        replace_verified(&target, &bytes, &digest).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    #[test]
    fn checksum_alone_cannot_install_non_executable_or_wrong_architecture() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, b"original").unwrap();
        for bytes in [vec![0u8; 64], {
            let mut elf = vec![0u8; 64];
            elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
            elf[18] = 255;
            elf
        }] {
            let digest = format!("{:x}", Sha256::digest(&bytes));
            assert!(replace_verified(&target, &bytes, &digest).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), b"original");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn checksum_failure_preserves_existing_executable() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, b"original").unwrap();
        assert!(replace_verified(&target, b"invalid", &"ab".repeat(32)).is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"original");
    }
}
