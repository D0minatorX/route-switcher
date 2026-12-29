//! Installs the bundled Decky Loader plugin (Steam Deck) through pkexec.
use crate::{Outcome, run};
use std::path::{Path, PathBuf};

pub const PLUGIN_NAME: &str = "Route Switcher";
pub const DECKY_URL: &str = "https://decky.xyz";
const PKEXEC: &str = "/usr/bin/pkexec";
// Runs as root: replace the plugin folder, hand ownership to the plugins dir owner, restart Decky.
const SCRIPT: &str = r#"set -e
src="$1"; dest="$2"; plugins="$(dirname "$dest")"
rm -rf "$dest"
if [ "$3" = install ]; then
  mkdir -p "$plugins"
  cp -r "$src" "$dest"
  chown -R --reference="$plugins" "$dest" 2>/dev/null || true
fi
systemctl restart plugin_loader 2>/dev/null || true"#;

#[derive(Debug, PartialEq, Eq)]
pub struct DeckyStatus {
    pub homebrew: Option<PathBuf>,
    pub installed: bool,
    pub source: Option<PathBuf>,
}

/// First existing Decky homebrew root among the user's home and the Deck default.
pub fn find_homebrew(home: &Path, deck_root: &Path) -> Option<PathBuf> {
    [home.join("homebrew"), deck_root.to_path_buf()]
        .into_iter()
        .find(|p| p.join("plugins").is_dir())
}

/// A plugin folder is usable only when it contains the files Decky loads.
pub fn valid_source(dir: &Path) -> bool {
    ["plugin.json", "main.py", "dist/index.js"]
        .iter()
        .all(|f| dir.join(f).is_file())
}

pub fn find_source(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|d| valid_source(d)).cloned()
}

pub fn source_candidates(exe: &Path) -> Vec<PathBuf> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    vec![
        dir.join("decky-plugin"),
        dir.join("../decky-plugin"),
        dir.join("../../decky-plugin"),
        dir.join("../../../decky-plugin"),
        "/opt/route-switcher/decky-plugin".into(),
        "/usr/share/route-switcher/decky-plugin".into(),
    ]
}

/// Version string from a plugin folder's package.json.
pub fn plugin_version(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("version")?.as_str().map(str::to_owned)
}

fn parse_semver(v: &str) -> Vec<u64> {
    v.trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// True when `a` is a different (semver-wise) version than `b`.
pub fn versions_differ(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (parse_semver(a), parse_semver(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x != y
}

/// Stable content hash of the files Decky loads.
pub fn content_hash(dir: &Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in ["plugin.json", "main.py", "dist/index.js"] {
        std::fs::read(dir.join(f)).ok()?.hash(&mut h);
    }
    Some(h.finish())
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateState {
    NotInstalled,
    UpToDate,
    /// Installed and bundled versions differ.
    Version {
        installed: String,
        bundled: String,
    },
    /// Same version but files differ.
    Files,
}

pub fn update_state(installed_dir: &Path, bundled_dir: &Path) -> UpdateState {
    if !installed_dir.join("plugin.json").is_file() {
        return UpdateState::NotInstalled;
    }
    let (i, b) = (plugin_version(installed_dir), plugin_version(bundled_dir));
    if let (Some(i), Some(b)) = (&i, &b)
        && versions_differ(i, b)
    {
        return UpdateState::Version {
            installed: i.clone(),
            bundled: b.clone(),
        };
    }
    if content_hash(installed_dir) != content_hash(bundled_dir) {
        return UpdateState::Files;
    }
    UpdateState::UpToDate
}

impl DeckyStatus {
    pub fn update(&self) -> UpdateState {
        match (&self.homebrew, &self.source) {
            (Some(h), Some(s)) => update_state(&h.join("plugins").join(PLUGIN_NAME), s),
            _ => UpdateState::NotInstalled,
        }
    }
}

pub fn status(home: &Path, deck_root: &Path, candidates: &[PathBuf]) -> DeckyStatus {
    let homebrew = find_homebrew(home, deck_root);
    let installed = homebrew.as_ref().is_some_and(|h| {
        h.join("plugins")
            .join(PLUGIN_NAME)
            .join("plugin.json")
            .is_file()
    });
    DeckyStatus {
        homebrew,
        installed,
        source: find_source(candidates),
    }
}

fn elevated(
    runner: &dyn Fn(&str, &[&str]) -> Outcome<String>,
    src: &str,
    dest: &Path,
    mode: &str,
) -> Outcome<String> {
    let dest = dest.to_str().ok_or("Invalid plugin path")?;
    runner(
        PKEXEC,
        &["/bin/sh", "-c", SCRIPT, "route-switcher", src, dest, mode],
    )
}

pub fn install_with(
    runner: &dyn Fn(&str, &[&str]) -> Outcome<String>,
    st: &DeckyStatus,
) -> Outcome<String> {
    let home = st.homebrew.as_ref().ok_or("Decky Loader was not found")?;
    let src = st
        .source
        .as_ref()
        .ok_or("The bundled plugin was not found")?;
    let src = src.to_str().ok_or("Invalid plugin source path")?;
    let dest = home.join("plugins").join(PLUGIN_NAME);
    elevated(runner, src, &dest, "install")?;
    Ok("Decky plugin installed. Decky Loader was restarted.".into())
}

pub fn uninstall_with(
    runner: &dyn Fn(&str, &[&str]) -> Outcome<String>,
    st: &DeckyStatus,
) -> Outcome<String> {
    let home = st.homebrew.as_ref().ok_or("Decky Loader was not found")?;
    elevated(
        runner,
        "-",
        &home.join("plugins").join(PLUGIN_NAME),
        "remove",
    )?;
    Ok("Decky plugin removed. Decky Loader was restarted.".into())
}

pub fn install(st: &DeckyStatus) -> Outcome<String> {
    install_with(&run, st)
}
pub fn uninstall(st: &DeckyStatus) -> Outcome<String> {
    uninstall_with(&run, st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Mutex};

    fn plugin(dir: &Path) {
        fs::create_dir_all(dir.join("dist")).unwrap();
        for f in ["plugin.json", "main.py", "dist/index.js"] {
            fs::write(dir.join(f), "x").unwrap();
        }
    }

    #[test]
    fn detects_homebrew_and_install_state() {
        let t = tempfile::tempdir().unwrap();
        let (home, deck) = (t.path().join("h"), t.path().join("deck"));
        assert!(find_homebrew(&home, &deck).is_none());
        fs::create_dir_all(deck.join("plugins")).unwrap();
        assert_eq!(find_homebrew(&home, &deck), Some(deck.clone()));
        fs::create_dir_all(home.join("homebrew/plugins")).unwrap();
        assert_eq!(find_homebrew(&home, &deck), Some(home.join("homebrew")));
        let src = t.path().join("src");
        plugin(&src);
        let s = status(&home, &deck, &[t.path().join("none"), src.clone()]);
        assert!(!s.installed);
        assert_eq!(s.source, Some(src.clone()));
        plugin(&home.join("homebrew/plugins").join(PLUGIN_NAME));
        assert!(status(&home, &deck, &[]).installed);
    }

    #[test]
    fn incomplete_source_is_rejected() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("plugin.json"), "x").unwrap();
        assert!(!valid_source(t.path()));
    }

    #[test]
    fn install_and_uninstall_call_pkexec_with_paths() {
        let log = Mutex::new(Vec::new());
        let runner = |p: &str, a: &[&str]| -> Outcome<String> {
            log.lock().unwrap().push((p.to_owned(), a.join("|")));
            Ok(String::new())
        };
        let st = DeckyStatus {
            homebrew: Some("/home/deck/homebrew".into()),
            installed: false,
            source: Some("/opt/rs/decky-plugin".into()),
        };
        install_with(&runner, &st).unwrap();
        uninstall_with(&runner, &st).unwrap();
        let l = log.lock().unwrap();
        assert_eq!(l[0].0, "/usr/bin/pkexec");
        assert!(
            l[0].1.ends_with(
                "/opt/rs/decky-plugin|/home/deck/homebrew/plugins/Route Switcher|install"
            )
        );
        assert!(l[1].1.ends_with("|remove"));
        let none = DeckyStatus {
            homebrew: None,
            installed: false,
            source: None,
        };
        assert!(install_with(&runner, &none).is_err());
        assert!(uninstall_with(&runner, &none).is_err());
    }

    #[test]
    fn runner_failure_propagates() {
        let st = DeckyStatus {
            homebrew: Some("/h".into()),
            installed: false,
            source: Some("/s".into()),
        };
        let r = |_: &str, _: &[&str]| -> Outcome<String> { Err("denied".into()) };
        assert_eq!(install_with(&r, &st), Err("denied".into()));
    }

    fn write_plugin(dir: &Path, ver: &str, js: &str) {
        plugin(dir);
        fs::write(
            dir.join("package.json"),
            format!(r#"{{"version":"{ver}"}}"#),
        )
        .unwrap();
        fs::write(dir.join("dist/index.js"), js).unwrap();
    }

    #[test]
    fn update_state_detects_version_and_file_changes() {
        let t = tempfile::tempdir().unwrap();
        let (i, b) = (t.path().join("i"), t.path().join("b"));
        write_plugin(&b, "0.0.2", "a");
        assert_eq!(update_state(&i, &b), UpdateState::NotInstalled);
        write_plugin(&i, "0.0.1", "a");
        assert_eq!(
            update_state(&i, &b),
            UpdateState::Version {
                installed: "0.0.1".into(),
                bundled: "0.0.2".into()
            }
        );
        write_plugin(&i, "0.0.2", "a");
        assert_eq!(update_state(&i, &b), UpdateState::UpToDate);
        write_plugin(&i, "0.0.2", "changed");
        assert_eq!(update_state(&i, &b), UpdateState::Files);
    }

    #[test]
    fn semver_compare_ignores_padding_and_prefix() {
        assert!(!versions_differ("v1.0", "1.0.0"));
        assert!(versions_differ("0.0.1", "0.0.10"));
    }
}
