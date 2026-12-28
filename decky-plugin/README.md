# Route Switcher for Decky Loader

Standalone Decky plugin: pick the preferred connection (Wi-Fi/Ethernet) and split-tunnel VPN traffic by destination (IP/CIDR), with per-Steam-game route preferences saved. It needs no desktop app. If the Route Switcher desktop app is detected (binary, `~/.config/route-switcher`, or a running process) the plugin shows a "Linked" badge and reads/writes the same files (`apps.json`, `split.json`, `preference.json`, `original.json`); otherwise it keeps the same schema in its own settings dir and copies it to the desktop config once the app appears (newest wins).

## Install
1. Install [Decky Loader](https://decky.xyz) on the Steam Deck.
2. Build: `./build.sh` (needs node 18+, npm, zip) -> `Route Switcher.zip`.
3. Decky settings -> Developer -> "Install plugin from ZIP", pick the zip (or unzip into `~/homebrew/plugins/`).
4. Open the Quick Access menu (...) -> Route Switcher.

The backend runs as root (`_root` flag), so no polkit prompts. It only uses `nmcli`, `ip` and python3 stdlib. Rules are tagged (table/priority 5253, route proto 253) and cleared on unload and startup.

## Behaviour
- Split tunnel needs an active VPN. "Only selected via VPN" adds routes via the tunnel; "Everything via VPN except selected" bypasses the VPN for the listed destinations. IPv4 and IPv6 CIDRs are accepted (IPv6 bypass is not set up on the default route).
- Per-game routes are stored (System/VPN/Bypass) but not enforced yet; enforcement needs the cgroup wrapper (planned).

## Tests
`python3 -m unittest discover -s tests -v`
