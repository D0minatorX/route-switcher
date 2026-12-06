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

Version 0.3.1: Settings exposes the installed app version and GitHub release checks. Tests cover stable-only semantic version ordering, exact repository/architecture asset selection, checksum rejection, wrong ELF architecture, preservation on failure, atomic native replacement and executable permissions. Native smoke checks the Settings version and update button, and ensures preview mode does not contact GitHub. A separately invoked network test verifies the published release download and launches its verified executable in a temporary directory with --version; it does not change the installed app.
