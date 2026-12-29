# Route Switcher

A native GTK4/libadwaita desktop app for NetworkManager. Written in Rust. Version 0.0.7. Choose internet preferences, keep LAN connections available, and launch apps with VPN-aware IPv4 routing.

![Connection overview](connection-overview.png)

## Install and start

Download the full portable ZIP from [GitHub Releases](https://github.com/D0minatorX/route-switcher/releases/latest) and extract it. The release includes three native Rust executables in `dist/`: `route-switcher`, `route-switcher-netns` and `route-switcher-install`. Keep the entire `dist/` folder together, including its icons. Run `./dist/route-switcher` to open the portable application. Close and reopen an older instance after updating.

For a system-wide installation, run the native installer from a normal terminal and authenticate as administrator:

```sh
pkexec "$(realpath dist/route-switcher-install)" --source "$(realpath dist)"
```

This installs the app at `/opt/route-switcher`, its helper at `/usr/local/libexec/route-switcher-netns`, the authorization policy, desktop launcher and icons. Use the same command to update. To install or update only the helper, use **Settings** in the running app. Runtime dependencies for the provided x86_64 binaries: glibc 2.39+, GTK 4.20+, libadwaita 1.6+, NetworkManager/nmcli, iproute2, nftables, polkit/pkexec and runuser. The helper requires a Linux kernel with pidfd and close_range support.

Build from source using Rust Cargo, GTK/libadwaita development packages and pkg-config:

```sh
cargo build --workspace --release --locked
```

Create `dist/`, copy the three resulting executables from `target/release/` into it, and copy `assets/icons/` to `dist/assets/icons/` before distributing the portable bundle. Existing settings remain compatible. The application, helper, installer, speed sampler and tests are Rust. The optional native GNOME panel indicator has a small JavaScript UI bridge, as required by GNOME Shell; it contains no traffic measurement or routing logic. There are no legacy Python implementations or build/install scripts.

Restore saved priorities is the undo button beside the header appearance control. The connection overview shows the last successful update in local time; hover over it for the full timestamp. Failed checks are labeled explicitly.

The header appearance button selects System, Light, or Dark. Dark mode uses black backgrounds. Accent colors come from the system. The app loads native libadwaita styling within its own process so global custom GTK CSS cannot force both appearance modes to the same palette. No system theme files are changed.

### Native GNOME top bar speed

Click the visible **Tray settings** button beside **Profiles**, then choose **Download** or **Upload** under **Top bar speed**. The choice is saved separately from routing profiles. **Install top bar indicator…** installs and enables the dedicated **Route Switcher Speed** GNOME extension for your account, without administrator access. The same installation is available with `./dist/route-switcher --install-panel`. A newly installed extension requires one logout and login on GNOME 51; the app does not end your session automatically. The extension supports the verified GNOME 51 API.

The native panel button follows GNOME's theme and displays an arrow plus readable speed text. Click to open or focus Route Switcher. Closing the window keeps the Rust app and speed monitor running while the panel is attached. Use **Quit Route Switcher** in the appearance menu to stop them. Disabling the extension brings a hidden app window back so it remains reachable. When the app is stopped, the button shows a dash; clicking starts the installed app.

Speeds update about once per second in decimal B/s, kB/s, MB/s or GB/s. The Rust sampler adds physical adapter traffic, including local transfers, and excludes virtual VPN/bridge/veth interfaces to avoid double counting. This is measured throughput, not a speed test or a claim that every byte is internet traffic. New adapters, counter resets and long sampling gaps start a fresh measurement rather than producing a spike. No routing changes, root access or polling processes are needed for the meter.

Automatic connection checks run silently without dimming controls or flashing the spinner. A foreground action invalidates older pending observations, so a delayed refresh cannot overwrite newer state. The idle status row is hidden; progress and errors remain visible when relevant.

The **Info** button expands the live device/type/state/connection table. **Copy diagnostic report** copies a report with names, addresses, application details and raw logs omitted. **Refresh** (Ctrl+R) rereads observations; per-device internet labels use NetworkManager’s last connectivity result, not a new internet probe. Unknown connectivity remains unverified. A direct physical route is labeled Direct connection with a network icon, including when a separate Tailscale/private-network tunnel is active. Only an effective internet tunnel is labeled as the internet VPN. The actual IPv4 route is shown separately from the preferred adapter; a connected VPN alone does not prove that the effective route uses it. The flow highlights the actual physical source independently of the saved preference, including Automatic/system mode. For NetworkManager WireGuard profiles with a single numeric endpoint, it looks up the endpoint route with the configured WireGuard packet mark to find Wi-Fi or Ethernet. Unsupported/ambiguous VPN underlays remain unverified. The Internet node uses the system accent when NetworkManager reports full connectivity; other states remain neutral.

## Connection preference

Choose **Wi-Fi** or **Ethernet** to save IPv4 and IPv6 route metrics of 100 for the preferred physical type and 2000 for the secondary type. Both links remain connected. Changes apply to saved Wi-Fi and Ethernet profiles; apply again after adding new profiles. Existing sessions may reconnect. Local subnet routes remain in place; overlapping local subnets may require explicit routing.

The original metrics are saved before changing a profile. **Restore saved priorities** restores saved values and reapplies active physical links. A failed reapply retains the recovery backup. Backup: `~/.local/state/route-switcher/original.json`. NetworkManager controls authorization to edit profiles. The app never edits or disconnects VPN profiles, changes DNS, or disables kill switches.

The selected card displays the saved preference; a separate route summary and connection status lines show current observations. These observations are not an end-to-end VPN leak test. Third-party routing changes can override the preference.

## Combine connections: both choices

### Combine both for speed

**Combine both for speed…** adds a weighted IPv4 multipath default route (metric 99) over one connected Wi-Fi and one connected Ethernet adapter, using NetworkManager runtime changes only. No extra software or subscription is needed. Choose a **Wi-Fi share** and **Ethernet share** from 1 to 10. Combining asks for administrator authorization once, so the helper can set `net.ipv4.fib_multipath_hash_policy=1` (install or update the helper first). That setting lasts until reboot. If Route Switcher finds it reset (for example after a reboot), it stops combining and asks you to combine again.

New connections are shared between both links, so multi-connection downloads and several apps add up. A single download stream or game connection uses only one link. Some sites may ask you to sign in again because you appear from two addresses. Tethered phones may use mobile data. IPv6 is unchanged.

While Route Switcher is running, each link is pinged every 5 seconds. A link that disconnects or fails three times is skipped, and is added back after three successful checks if its connection and gateway are unchanged. A VPN that takes over the default route stops combining; an idle private network such as Tailscale does not. **Stop combining** reapplies the saved profiles. Per-app launch is off while combined.

### Choose connection by app

Open the searchable app list, assign Wi-Fi or Ethernet, and use that app's **launch** button. Assignments are saved in `~/.config/route-switcher/apps.json`. Apps started elsewhere and already-running instances keep their existing routing. This is a launcher, not a way to move existing process sockets between interfaces. Close an existing instance first, especially browsers and Steam.

The **Install helper / Update helper** button installs the native Rust `route-switcher-netns` executable root-owned at `/usr/local/libexec/route-switcher-netns` and the matching polkit policy using normal administrator authentication. It detects outdated helpers and policies. Each routed launch uses the dedicated `local.routeswitcher.launch` action and requires admin authentication; permissions are not cached. In a session with privilege elevation restricted (such as this agent), the UI explains how to open the app normally or copy a terminal install command. Per-app launches also request authorization. Requires `pkexec`, `runuser`, nftables and iproute2. The helper creates a temporary network namespace and veth pair, a separate IPv4 routing table and input-interface rule, DNS from the effective VPN interface when connected, otherwise the selected physical connection, and narrowly scoped NAT rules. The application runs as your desktop user, never root. The helper monitors the session and removes its resources when it ends. If isolation or process termination cannot be confirmed, it reports the failure and retains protective resources for administrator recovery. IPv6 is disabled only inside the temporary namespace. Ordinary hostname resolution uses a session NSS configuration and the selected DNS servers; the helper verifies those mounts before launching. Per-app launches do not change global routes, DNS, interface metrics or sysctls; the only exception is combining links, where `--multipath on` sets `net.ipv4.fib_multipath_hash_policy=1` until reboot.

IPv4 forwarding must already be enabled. Strict reverse-path filtering may need to be configured as loose in system settings. An existing host firewall can block forwarding; the app adds temporary per-session iptables FORWARD accepts for the app's veth only, removed on exit; its own nft table still restricts where that traffic can go. Firewalls with their own nft drop chains (e.g. firewalld) can still block it. Per-app routing covers outbound IPv4. LAN broadcasts, inbound hosting, Flatpak/portal handoffs, D-Bus activation and applications that reuse an existing process can require a normal launch.

With a full-tunnel IPv4 VPN, per-app internet traffic goes through the effective VPN interface (verified from the live route lookup), while connected local IPv4 subnets go through the selected physical adapter. The VPN must allow forwarded traffic and LAN access. The helper adds an unreachable fallback route so losing the VPN cannot fall through to a physical internet default. It stops launched apps if verified protection, interface identity or the selected local subnet changes. Unsupported or unverifiable policy-based IPsec is rejected. Split-tunnel configurations with an unprotected effective internet route are rejected. This is not a replacement for the VPN kill switch. One ordinary VPN tunnel shares one physical internet underlay for all apps; this option does not split that tunnel across adapters.

The header **Refresh** button reloads adapter carrier state, NetworkManager status, VPN status and the Info table. Ethernet with carrier but no active IP configuration is shown as **Cable connected**, rather than offline. A connected profile is not assumed to have internet access.

The app list shows saved assignments, app icons and active routed-launch status. Session records validate the supervisor PID’s process start identity, avoiding false running status when a PID is reused. Launch failures open an error dialog with a redacted diagnostic-copy action and also appear in the status area. Details: `~/.local/state/route-switcher/app-launch.log`.

## Profiles

**Profiles** offers Automatic, Gaming, Work VPN and named custom snapshots. Automatic restores saved route metrics and clears app assignments; it does not implement a separate failover daemon. Gaming prefers Wi-Fi and preserves app assignments. Work VPN requires a currently effective full-tunnel IPv4 VPN route before any changes, then prefers Wi-Fi and preserves app assignments. A single VPN tunnel may retain its existing physical underlay until the VPN reconnects; the app does not force a reconnection.

Save current setup stores the physical preference and app assignments; optionally require an effective VPN when applying it. All profiles, including the preloaded profiles, can be edited, renamed or deleted. Edits cover the preferred adapter, VPN requirement and whether to preserve current app assignments or restore saved assignments. Deleted preloaded profiles stay removed after relaunch. Editing or deleting a profile does not change current network routes; Apply uses its saved settings. Successful Save and Apply actions remember the selected profile in `~/.config/route-switcher/active-profile.json`; the name is restored on refresh and relaunch. Existing system-mode settings with no app overrides are also recognized as Automatic even without a separate profile marker. If the saved preference or app assignments change, the display switches to Custom instead of claiming the old profile is still active. Applying does not launch apps or start/stop VPNs. Profiles persist in `~/.config/route-switcher/profiles.json`. If applying network preferences fails, existing app assignments remain intact.

## Animated connection flow

Rounded connection pills use the system accent and the app’s light or black appearance. Thin joined arrows highlight the actual physical internet source. With an effective internet VPN route, the path enters and leaves the VPN pill; direct connections bypass the dimmed VPN pill. Moving particles indicate an available route, not measured bandwidth or packet capture. Animation pauses when NetworkManager does not report full internet connectivity, when the widget is unmapped, or when system animations are disabled. Narrow windows use a vertical route diagram.

## Validation

See [verification](verification.md) for the checks run before release.

The Rust suite covers settings persistence and recovery, effective routing observations, helper validation, flow geometry, and installer staging. Run `cargo test --workspace --all-targets --release --locked` and `cargo clippy --workspace --all-targets --release --locked -- -D warnings`. Six additional GTK tests require a private display and can be run with `cargo test --release -p route-switcher -- --ignored --nocapture`.

`dist/route-switcher --demo --smoke-test` exercises the native desktop without changing routes. Add `--snapshot-dir PATH` to export previews.

Live privileged forwarding, VPN-loss teardown, physical dual-link switching and combined-link performance require separate live testing. Automated checks use temporary settings, synthetic routing fixtures and isolated UI instances. They do not establish live network performance.

## Uninstall

For a user-only installation, delete `~/.local/share/applications/local.routeswitcher.App.desktop`. For a system installation, remove `/opt/route-switcher`, `/usr/share/applications/local.routeswitcher.App.desktop`, the `local.routeswitcher.App.png` icon files under `/usr/share/icons/hicolor`, and `/usr/share/polkit-1/actions/local.routeswitcher.policy` with administrator authorization. Close all routed apps first. Restore priorities in the app before deleting its recovery state if desired. The optional helper can be removed with system authorization by deleting `/usr/local/libexec/route-switcher-netns` after routed apps exit. User configuration/state stays under `~/.config/route-switcher` and `~/.local/state/route-switcher`.

## App icon

Icon concept 03: green Wi-Fi and white Ethernet on charcoal. Master image: `assets/icon-master.png`; launcher sizes 16–1024 pixels: `assets/icons/hicolor`. System installation copies them to the system icon theme; user-only installation uses your user icon theme. Desktop entry and application ID both use `local.routeswitcher.App` for correct dock grouping.

## GitHub releases and updates

Repository: https://github.com/D0minatorX/route-switcher

Open the gear **Settings** button to see the installed application version and select **Check for updates**. The app reads the latest stable GitHub release; it never installs a prerelease or downgrades. When an update is available, **Update to …** downloads the matching Linux executable, verifies GitHub's SHA-256 digest and native ELF architecture, then replaces the app atomically. Close and reopen the app after installation. Profiles, saved priorities and indicator preferences remain in their existing user directories.

Portable/user-owned installations support in-app replacement. Administrator-owned system installations use the full release bundle and the native system installer command above. The app reports this requirement instead of writing to protected system directories. There is no background polling, GitHub sign-in or stored access token.

Maintainers: publish stable semantic version tags such as `v0.0.7`, upload the full portable ZIP plus a standalone app named `route-switcher-linux-x86_64` (or `route-switcher-linux-aarch64`) and let GitHub generate its asset digest. Standalone app assets must remain compatible with the installed helper; a release requiring a new helper must provide the full bundle and omit the standalone asset until a coordinated updater is available. The runtime dependencies listed above apply to release executables. Source builds use `cargo build --release --locked`.
