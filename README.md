# Route Switcher

### Your connections. Your choice.

A native Rust app for Linux that puts you in control of your internet route—while keeping your other connections available for local devices and games.

![Connection overview](docs/connection-overview.png)

**Version 0.0.1** · [Download](https://github.com/D0minatorX/route-switcher/releases/latest) · [Full guide](docs/guide.md)

## ✨ What it does

- **Choose Wi-Fi or Ethernet** for internet access while keeping both connected.
- **See your route live**, with animated flow, internet status and VPN-aware detection.
- **Save your setup** with editable profiles and per-app routing assignments.
- **Explore combined connections**, including multi-flow balancing and supported bonding-provider integration. Speed gains depend on your network and provider.
- **Make it yours** with system accent colors, light mode and a true black dark mode.
- **Watch your speed** with an optional native GNOME top bar indicator for download or upload.

## 🚀 Get started

1. Download the **Linux x86_64 portable ZIP** from [Releases](https://github.com/D0minatorX/route-switcher/releases/latest).
2. Extract it and run `dist/route-switcher`. Keep the `dist` folder together.
3. Choose your preferred connection. Open **Settings ⚙** to install the optional system helper for per-app routing.

For a system-wide installation, run this from the extracted folder and authenticate:

```sh
pkexec "$(realpath dist/route-switcher-install)" --source "$(realpath dist)"
```

**Updates:** open **Settings → Check for updates**. User-owned installs update in place with checksum verification; system-wide installs use the release bundle and installer. Close and reopen after updating. Your saved profiles stay in place.

**Speed indicator:** open **Tray settings** beside **Profiles**. Choose Download or Upload and install the indicator. A new GNOME extension needs one logout/login.

## Before you install

The supplied build needs **Linux x86_64, glibc 2.39+, GTK 4.20+, libadwaita 1.6+ and NetworkManager**. Routing features use `nmcli`, `iproute2`, `nftables`, `polkit` and `runuser`. The optional top bar indicator supports **GNOME 51** and uses a small Shell UI bridge; the app, helper and speed monitor are Rust.

VPN LAN access depends on your VPN settings. Combining links does not guarantee a faster single download. See the [full guide](docs/guide.md) for routing details, recovery and uninstall instructions.

## Build it yourself

With Rust and the GTK/libadwaita development packages installed:

```sh
cargo build --workspace --release --locked
```

[Build, installation and troubleshooting details →](docs/guide.md)
