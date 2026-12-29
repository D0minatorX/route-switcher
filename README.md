# Route Switcher

![Route Switcher — Wi-Fi for internet. Ethernet for your LAN.](docs/social-preview.png)

<p align="center">
  <a href="https://github.com/D0minatorX/route-switcher/releases/latest"><img src="docs/release-badge.svg" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/built_with-Rust-dea584" alt="Built with Rust">
  <img src="https://img.shields.io/badge/platform-Linux-77cf91" alt="Linux">
</p>

A native Linux app for choosing your internet connection while keeping other connections ready for local devices and LAN games. **Version 0.0.7.**

<p align="center"><a href="https://github.com/D0minatorX/route-switcher/releases/latest"><strong>↓ Download for Linux</strong></a> · <a href="docs/guide.md">Full guide</a> · <a href="https://github.com/D0minatorX/route-switcher/issues">Report a bug / suggest a feature</a></p>

![Animated connection flow preview](docs/connection-flow.gif)

<details>
<summary>See the full app</summary>

![Route Switcher desktop app](docs/connection-overview.png)

</details>

## ✨ What it does

- **Choose Wi-Fi or Ethernet** for internet access while keeping both connected.
- **See your route live**, with animated flow, internet status and VPN-aware detection.
- **Save your setup** with editable profiles and per-app routing assignments.
- **Combine Wi-Fi and Ethernet** with no extra software: new connections are shared between both links. Speed gains depend on your network and how many connections your apps open.
- **Make it yours** with system accent colors, light mode and a true black dark mode.
- **Watch your speed** with an optional native GNOME top bar indicator for download or upload.
- **Control UFW** incoming traffic from an IPv4 or IPv6 address in Settings (administrator authentication required; UFW must be enabled separately).
- **Split tunnel** apps: send chosen apps through the VPN or around it.

## 🚀 Get started

1. Download the **Linux x86_64 portable ZIP** from [Releases](https://github.com/D0minatorX/route-switcher/releases/latest).
2. Extract it and run `dist/route-switcher`. Keep the `dist` folder together.
3. Choose your preferred connection. Open **Settings ⚙** to install the optional system helper for per-app routing.

For a system-wide installation, run this from the extracted folder and authenticate:

```sh
pkexec "$(realpath dist/route-switcher-install)" --source "$(realpath dist)"
```

**Updates:** open **Settings → Check for updates**. User-owned installs update in place with checksum verification; system-wide installs use the release bundle and installer. The app restarts automatically after updating. Your saved profiles stay in place.

**Speed indicator:** open **Tray settings** beside **Profiles**. Choose Download or Upload and install the indicator. A new GNOME extension needs one logout/login.

**Decky plugin (Steam Deck):** click **Decky plugin…** beside **Split tunnel…** to install or remove the bundled Game Mode plugin. It detects Decky Loader (https://decky.xyz), asks for administrator authorization and restarts Decky. The plugin works on its own too. Keep `dist/decky-plugin/` with the release bundle.

**Decky plugin updates:** the app dialog shows **Update plugin** when the installed plugin is older than the bundled one. The plugin also has an Updates section that checks GitHub releases and verifies SHA256SUMS before installing.

## Before you install

The supplied build needs **Linux x86_64, glibc 2.39+, GTK 4.20+, libadwaita 1.6+ and NetworkManager**. Routing features use `nmcli`, `iproute2`, `nftables`, `polkit` and `runuser`. The optional top bar indicator supports **GNOME 51** and uses a small Shell UI bridge; the app, helper and speed monitor are Rust.

VPN LAN access depends on your VPN settings. Combining links does not guarantee a faster single download. See the [full guide](docs/guide.md) for routing details, recovery and uninstall instructions.

## Build it yourself

With Rust and the GTK/libadwaita development packages installed:

```sh
git clone https://github.com/D0minatorX/route-switcher.git
cd route-switcher
cargo build --workspace --release --locked
```

[Build, installation and troubleshooting details →](docs/guide.md)

---

Built for the small networking problem that gets in the way of a good game. If Route Switcher helps you, **[give it a star](https://github.com/D0minatorX/route-switcher)** or share it with a friend who uses both Wi-Fi and Ethernet. [Contributions welcome.](CONTRIBUTING.md)
