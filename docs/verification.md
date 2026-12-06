# Rust application and GNOME indicator verification

Verified 2026-12-06 after the layout and native GNOME indicator update. Legacy implementations and migration checkpoints remain removed.

- Release workspace tests: 102 passed (68 core/helper, 21 installer, 13 desktop).
- Private-display GTK tests: nine passed, covering profiles, close during mutation, assignment errors, stale routing and diagnostics, plus speed D-Bus properties, persisted direction, activation and close-to-panel lifecycle.
- Workspace formatting, strict release Clippy and native release build passed.
- Native demo smoke with screenshot export passed on an isolated Wayland display.
- Actual rebuilt bundle staged through the native installer; all three installed executable bytes matched.
- Existing routing profiles and the installed native launcher remain unchanged. The panel direction uses a separate indicator.json preference.
- GNOME 51 native extension loaded in an isolated full Shell session without extension errors. Its rendered label followed live Rust rate and download/upload changes. App activation and panel lifecycle were checked.
- A new extension requires one logout/login in the user session before GNOME can discover it; no user session was restarted.

The application, helper, installer, speed sampler and tests are Rust. The optional GNOME panel bridge is JavaScript, authorized specifically for the native Aura Glass-style integration. Icons, native previews, UI styling, Cargo metadata and the authorization policy remain as supporting assets/configuration. Build artifacts are excluded from the release.

No live routing changes or privileged helper replacement were performed. Actual packet forwarding, VPN-loss teardown and physical bonding performance remain unverified.

Periodic-refresh fix: a GTK regression test reproduced the former automatic-refresh control dimming, then passed with silent observations. A second GTK test verifies that successful idle state has no Ready label and that a completed older observation cannot publish after a foreground action. Progress/errors remain available.

Tray-settings discoverability: the native smoke locates the labeled Tray settings button beside Profiles, opens its popover, verifies the installer and both download/upload choices, and exports tray-settings.png.

Version 0.0.1: Settings exposes the installed app version and GitHub release checks. Tests cover stable-only semantic version ordering, exact repository/architecture asset selection, checksum rejection, wrong ELF architecture, preservation on failure, atomic native replacement and executable permissions. Native smoke checks the Settings version and update button, and ensures preview mode does not contact GitHub. A separately invoked network test verifies the published release download and launches its verified executable in a temporary directory with --version; it does not change the installed app.

## Public release and repository audit

The public unauthenticated GitHub API reports stable v0.0.1 with the Linux app, portable ZIP and SHA256SUMS assets. The release-download integration test passed again, verifying the standalone executable and running --version. The publicly downloaded portable ZIP matched its GitHub SHA-256 digest, passed ZIP integrity checks and installed all three native binaries into a temporary staging root with identical bytes. All 102 default unit tests passed again. No live routing or privileged system files were changed.

The README now embeds the social card directly. Its release badge is stored in this repository, matches the Cargo app version, and links to the real release; it no longer depends on the external service that returned the earlier no-releases image. Local README/guide links and image paths were checked. Native UI behavior is unchanged by these documentation corrections.

The public GitHub page was checked in a logged-out browser: the banner loaded at 1280×640, the local release badge loaded at 105×24 and displayed v0.0.1, and the sidebar showed Route Switcher 0.0.1 as the latest release.
