use super::*;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

fn fixture(home: &Path, vpn: bool) -> Service {
    let mut service = Service::with_home(home.to_owned());
    service.runner = Arc::new(move |cmd: &str, args: &[&str]| {
        let out = match (cmd, args) {
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-t",
                    "-f",
                    "DEVICE,TYPE,STATE,CONNECTION",
                    "device",
                    "status",
                ],
            ) => {
                r"wlan0:wifi:connected:Private\: SSID
enp3s0:ethernet:unmanaged:LAN
tailscale0:tun:connected (externally):Private tailnet
wg0:wireguard:connected:WireGuard"
            }
            ("ip", ["-j", "-4", "rule", "show"]) => {
                r#"[{"priority":0,"src":"all","table":"local"},{"priority":32766,"src":"all","table":"main"}]"#
            }
            (
                "ip",
                ["-j", "-4", "route", "show", "table", "all"]
                | ["-j", "-4", "route", "get", "fibmatch", _],
            ) => {
                if vpn {
                    r#"[{"dst":"default","dev":"wg0","table":"51820"}]"#
                } else {
                    r#"[{"dst":"default","dev":"wlan0"}]"#
                }
            }
            ("ip", ["-j", "address", "show"]) => {
                r#"[{"ifname":"enp3s0","addr_info":[{"family":"inet","local":"192.168.10.2","prefixlen":24,"scope":"global"}]}]"#
            }
            ("ip", ["-j", "-d", "link", "show"]) => {
                r#"[{"ifname":"wg0","linkinfo":{"info_kind":"wireguard"}},{"ifname":"enp3s0","flags":["LOWER_UP"]}]"#
            }
            ("ip", ["-j", "-4", "route", "get", "1.1.1.1"]) => {
                if vpn {
                    r#"[{"dev":"wg0"}]"#
                } else {
                    r#"[{"dev":"wlan0"}]"#
                }
            }
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.CON-UUID",
                    "device",
                    "show",
                    "wg0",
                ],
            ) => "vpn-id",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "--escape",
                    "no",
                    "-g",
                    "wireguard.peers",
                    "connection",
                    "show",
                    "vpn-id",
                ],
            ) => "key endpoint=203.0.113.8:443 allowed-ips=0.0.0.0/0",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "wireguard.fwmark",
                    "connection",
                    "show",
                    "vpn-id",
                ],
            ) => "0x1234",
            ("ip", ["-j", "-4", "route", "get", "203.0.113.8", "mark", "4660"]) => {
                r#"[{"dev":"enp3s0"}]"#
            }
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.IP4-CONNECTIVITY",
                    "device",
                    "show",
                    "enp3s0",
                ],
            ) => "1 (none)",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.IP4-CONNECTIVITY",
                    "device",
                    "show",
                    "wlan0",
                ],
            ) => "4 (full)",
            ("nmcli", ["--wait", "20", "networking", "connectivity"]) => "full",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-f",
                    "DEVICE,TYPE,STATE,CONNECTION",
                    "device",
                    "status",
                ],
            ) => "private details",
            _ => panic!("Unexpected command {cmd} {args:?}"),
        };
        Ok(out.into())
    });
    service
}

#[test]
fn private_tunnel_does_not_change_direct_route_and_lan_is_distinct() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    let data = s.snapshot().unwrap();
    assert_eq!(data["effective"]["vpn"], false);
    assert_eq!(data["effective"]["physical_device"], "wlan0");
    assert_eq!(data["devices"][0]["connection"], "Private: SSID");
    assert_eq!(data["devices"][1]["connectivity"], "none");
    assert_eq!(data["devices"][1]["addresses"][0], "192.168.10.2/24");
    assert_eq!(data["devices"][1]["carrier"], true);
    assert!(
        data["tunnels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["device"] == "tailscale0")
    );
    let report = s.diagnostics(&data);
    for private in ["SSID", "wlan0", "192.168", "private details", "tailnet"] {
        assert!(!report.contains(private));
    }
}
#[test]
fn vpn_underlay_uses_marked_route() {
    let dir = tempdir().unwrap();
    let data = fixture(dir.path(), true).snapshot().unwrap();
    assert_eq!(data["effective"]["vpn"], true);
    assert_eq!(data["effective"]["physical_device"], "enp3s0");
}
#[test]
fn reject_ambiguous_nmcli_rows_and_exec_codes() {
    for bad in [
        "missing:fields",
        "wlan0:wifi:connected:broken:columns",
        "wlan0:wifi:connected:dangling\\",
    ] {
        assert!(network::parse_devices(bad).is_err());
    }
    assert_eq!(
        desktop_command(
            r#"editor "a b" %% %c %k %U '$(id)'"#,
            "My Editor",
            "/a.desktop"
        )
        .unwrap(),
        ["editor", "a b", "%", "My Editor", "/a.desktop", "$(id)"]
    );
    assert!(desktop_command("app %Z", "App", "/a.desktop").is_err());
}
#[test]
fn legacy_v1_edit_delete_and_v2_readback() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    fs::create_dir_all(&s.paths.config).unwrap();
    let db = s.paths.config.join("profiles.json");
    fs::write(
        &db,
        r#"{"Legacy":{"mode":"wifi","apps":{"game.desktop":"wifi"},"require_vpn":false}}"#,
    )
    .unwrap();
    assert_eq!(
        s.profiles().unwrap()["Legacy"]["apps"]["game.desktop"],
        "wifi"
    );
    s.update_profile("Gaming", "LAN party", "ethernet", json!({}), false, true)
        .unwrap();
    assert!(
        s.update_profile("LAN party", "Work VPN", "wifi", json!({}), false, false)
            .is_err()
    );
    s.delete_profile("Automatic").unwrap();
    let read = Service::with_home(dir.path().into()).profiles().unwrap();
    assert!(read.get("Automatic").is_none());
    assert!(read.get("Gaming").is_none());
    assert_eq!(read["LAN party"]["keep_apps"], true);
    let stored: Value = serde_json::from_slice(&fs::read(db).unwrap()).unwrap();
    assert_eq!(stored["version"], 2);
    assert_eq!(stored["deleted_defaults"], json!(["Automatic", "Gaming"]));
    assert_eq!(
        stored["profiles"]["Legacy"]["apps"],
        json!({"game.desktop":"wifi"})
    );
}
#[test]
fn saved_marker_survives_restart_rename_and_assignment_change() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    s.save_profile("Setup", false).unwrap();
    let new = Service::with_home(dir.path().into());
    assert_eq!(new.active_profile().as_deref(), Some("Setup"));
    new.update_profile("Setup", "Mine", "system", json!({}), false, false)
        .unwrap();
    assert_eq!(new.active_profile().as_deref(), Some("Mine"));
    new.save_app_rule("game.desktop", "wifi").unwrap();
    assert_eq!(new.active_profile(), None);
    assert!(
        new.update_profile("Mine", "oops", "system", json!({"app":"bad"}), false, false)
            .is_err()
    );
}
#[test]
fn vpn_requirement_rejects_before_mutation() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    s.save_app_rule("old.desktop", "wifi").unwrap();
    assert!(s.apply_profile("Work VPN").unwrap_err().contains("VPN"));
    assert_eq!(s.app_rules(), json!({"old.desktop":"wifi"}));
    assert!(!s.paths.state.join("original.json").exists());
}
#[test]
fn corrupt_stores_survive_failed_edit() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    fs::create_dir_all(&s.paths.config).unwrap();
    let db = s.paths.config.join("profiles.json");
    fs::write(&db, "{").unwrap();
    assert!(s.save_profile("Mine", false).is_err());
    assert_eq!(fs::read_to_string(db).unwrap(), "{");
}
#[test]
fn stale_session_cannot_claim_reused_pid() {
    let dir = tempdir().unwrap();
    let s = fixture(dir.path(), false);
    let sessions = s.paths.state.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let pid = std::process::id();
    let file = sessions.join(format!("{pid}.json"));
    fs::write(&file, json!({"pid":pid,"start":"different"}).to_string()).unwrap();
    assert_eq!(s.sessions(), json!([]));
    assert!(!file.exists());
    fs::write(
        &file,
        json!({"pid":pid,"start":apps::process_start(pid).unwrap()}).to_string(),
    )
    .unwrap();
    assert_eq!(s.sessions()[0]["pid"], pid);
}
#[test]
fn metric_backup_survives_switches_and_failed_restore() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    let dir = tempdir().unwrap();
    let mut s = fixture(dir.path(), false);
    let ops = Arc::new(Mutex::new(Vec::new()));
    let events = ops.clone();
    let fail = Arc::new(AtomicBool::new(false));
    let deny = fail.clone();
    s.runner = Arc::new(move |cmd, args| {
        assert_eq!(cmd, "nmcli");
        let out = match &args[2..] {
            ["-g", "UUID", "connection", "show"] => "w-id\ne-id\nv-id",
            [
                "-g",
                "connection.type",
                "connection",
                "show",
                "uuid",
                "w-id",
            ] => "802-11-wireless",
            [
                "-g",
                "connection.type",
                "connection",
                "show",
                "uuid",
                "e-id",
            ] => "802-3-ethernet",
            [
                "-g",
                "connection.type",
                "connection",
                "show",
                "uuid",
                "v-id",
            ] => "wireguard",
            [
                "-g",
                "ipv4.route-metric",
                "connection",
                "show",
                "uuid",
                "w-id" | "e-id",
            ] => "-1",
            [
                "-g",
                "ipv6.route-metric",
                "connection",
                "show",
                "uuid",
                "w-id" | "e-id",
            ] => "600",
            [
                "connection",
                "modify",
                "uuid",
                uuid,
                "ipv4.route-metric",
                v4,
                "ipv6.route-metric",
                v6,
            ] => {
                assert!(matches!(*uuid, "w-id" | "e-id"));
                events.lock().unwrap().push(format!("{uuid} {v4} {v6}"));
                ""
            }
            [
                "-t",
                "-f",
                "DEVICE,TYPE,STATE,CONNECTION",
                "device",
                "status",
            ] => "wlan0:wifi:connected:LAN",
            ["device", "reapply", "wlan0"] => {
                if deny.load(Ordering::SeqCst) {
                    return Err("denied".into());
                } else {
                    ""
                }
            }
            args => panic!("unexpected {args:?}"),
        };
        Ok(out.into())
    });
    s.apply("wifi").unwrap();
    s.apply("ethernet").unwrap();
    let db = s.paths.state.join("original.json");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&db).unwrap()).unwrap(),
        json!({"w-id":["-1","600"],"e-id":["-1","600"]})
    );
    fail.store(true, Ordering::SeqCst);
    assert!(s.apply("restore").unwrap_err().contains("attention"));
    assert!(db.exists());
    fail.store(false, Ordering::SeqCst);
    s.apply("restore").unwrap();
    assert!(!db.exists());
    assert_eq!(ops.lock().unwrap().last().unwrap(), "e-id -1 600");
}
#[test]
fn balance_guard_only_blocks_tunnels_that_carry_the_default_route() {
    let dir = tempdir().unwrap();
    let rows = [json!({"type":"tun","state":"connected (externally)","device":"tailscale0"})];
    for (dst, dev, blocked) in [
        ("100.64.0.0/10", "tailscale0", false),
        ("default", "wlan0", false),
        ("default", "tailscale0", true),
        ("0.0.0.0/1", "wg0", true),
        ("128.0.0.0/1", "wg0", true),
    ] {
        let service = with_overrides(fixture(dir.path(), false), move |_, args| match args {
            ["-j", "-4", "route", "show", "table", "all"] => {
                Some(Ok(json!([{"dst":dst,"dev":dev,"table":"52"}]).to_string()))
            }
            _ => None,
        });
        assert_eq!(service.vpn_routed(&rows).unwrap(), blocked, "{dst} {dev}");
    }
}
#[test]
fn balance_route_validates_gateway_and_share() {
    assert!(backend::balance_route("127.0.0.1", 1).is_err());
    assert!(backend::balance_route("192.0.2.1", 0).is_err());
    assert!(backend::balance_route("192.0.2.1", 11).is_err());
    assert_eq!(
        backend::balance_route("192.0.2.1", 3).unwrap(),
        "0.0.0.0/0 192.0.2.1 99 weight=3"
    );
}
#[derive(Default)]
struct Multipath {
    hops: Vec<(String, u64)>,
    log: Vec<String>,
    deny_pkexec: bool,
    unplugged: bool,
    silent: Vec<String>,
    tunnel_default: bool,
    other_gateway: bool,
    stale_reads: u8,
    policy_reset: bool,
    metric: u32,
}
fn multipath(home: &Path) -> (Service, Arc<std::sync::Mutex<Multipath>>) {
    let state = Arc::new(std::sync::Mutex::new(Multipath {
        metric: 99,
        ..Multipath::default()
    }));
    let shared = state.clone();
    let mut service = Service::with_home(home.to_owned());
    service.runner = Arc::new(move |cmd, args| {
        let mut net = shared.lock().unwrap();
        if cmd == "/usr/bin/pkexec" {
            net.log.push(format!("pkexec {}", args.join(" ")));
            return if net.deny_pkexec {
                Err("dismissed".into())
            } else {
                Ok(String::new())
            };
        }
        if cmd == "cat" {
            return Ok(if net.policy_reset { "0\n" } else { "1\n" }.into());
        }
        if cmd == "ping" {
            let dev = args[args.len() - 2];
            return if net.silent.iter().any(|d| d == dev) {
                Err("no reply".into())
            } else {
                Ok(String::new())
            };
        }
        if cmd == "ip" {
            return Ok(match args {
                ["-j", "-d", "link", "show"] if net.tunnel_default => {
                    r#"[{"ifname":"wg0","linkinfo":{"info_kind":"wireguard"}}]"#.into()
                }
                ["-j", "-4", "route", "show", "table", "all"] if net.tunnel_default => {
                    r#"[{"dst":"default","dev":"wg0","table":"51820"}]"#.into()
                }
                ["-j", "-4", "route", "show", "default"] => {
                    let hops = net
                        .hops
                        .iter()
                        .map(|(d, w)| json!({"dev":d,"gateway":"192.0.2.1","weight":w}))
                        .collect::<Vec<_>>();
                    if net.stale_reads > 0 {
                        net.stale_reads -= 1;
                        return Ok("[]".into());
                    }
                    json!([{"metric":net.metric,"nexthops":hops}]).to_string()
                }
                _ => "[]".into(),
            });
        }
        Ok(match &args[2..] {
            ["-t", "-f", _, "device", "status"] => format!(
                "wlan987:wifi:connected:Wi-Fi\neth987:ethernet:{}:LAN",
                if net.unplugged {
                    "unavailable"
                } else {
                    "connected"
                }
            ),
            ["-g", "GENERAL.CON-UUID", "device", "show", dev] => (*dev).into(),
            ["-g", "IP4.GATEWAY", ..] if net.other_gateway => "192.0.2.254".into(),
            ["-g", "IP4.GATEWAY", ..] => "192.0.2.1".into(),
            ["-g", "GENERAL.IP4-CONNECTIVITY", ..] => "4 (full)".into(),
            ["-g", "ipv4.route-table", ..] => "254".into(),
            ["-g", "ipv4.never-default", ..] => "no".into(),
            ["-g", "ipv4.routing-rules", ..] => String::new(),
            ["device", "modify", dev, "+ipv4.routes", route] => {
                net.log.push(format!("modify {dev}"));
                let weight = route.rsplit_once('=').unwrap().1.parse().unwrap();
                net.hops.push((dev.to_string(), weight));
                String::new()
            }
            ["device", "reapply", dev] => {
                net.log.push(format!("reapply {dev}"));
                net.hops.retain(|(d, _)| d != dev);
                if net.unplugged && *dev == "eth987" {
                    return Err("not connected".into());
                }
                String::new()
            }
            other => panic!("Unexpected {other:?}"),
        })
    });
    (service, state)
}
#[test]
fn refused_authorization_leaves_every_device_untouched() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    net.lock().unwrap().deny_pkexec = true;
    assert!(service.apply_balance(1, 1).is_err());
    assert_eq!(
        net.lock().unwrap().log,
        ["pkexec /usr/local/libexec/route-switcher-netns --multipath on"]
    );
    assert!(!service.paths.state.join("preference.json").exists());
}
#[test]
fn shares_are_saved_replaced_and_stop_survives_an_unplugged_link() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    service.apply_balance(3, 2).unwrap();
    service.apply_balance(5, 1).unwrap();
    assert_eq!(
        net.lock().unwrap().hops,
        [("wlan987".to_string(), 5), ("eth987".to_string(), 1)]
    );
    let file = service.paths.state.join("preference.json");
    let saved = read_json(&file, Value::Null).unwrap();
    assert_eq!(saved["balance_links"][0]["weight"], 5);
    let rows = service.devices().unwrap();
    assert!(service.saved_balance_active(&rows).unwrap());
    net.lock().unwrap().unplugged = true;
    service.stop_balance().unwrap();
    assert!(net.lock().unwrap().hops.is_empty());
    assert_eq!(service.saved_mode().unwrap(), "system");
}
#[test]
fn failover_tick_reapplies_and_restores_only_the_failed_link() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    service.apply_balance(3, 2).unwrap();
    let mut state = backend::Failover::default();
    let mut tick = |count: usize| {
        net.lock().unwrap().log.clear();
        for _ in 0..count {
            service.failover_tick(&mut state).unwrap();
        }
        net.lock().unwrap().log.clone()
    };
    net.lock().unwrap().silent = vec!["eth987".into()];
    assert!(tick(2).is_empty());
    assert_eq!(tick(3), ["reapply eth987"]);
    assert_eq!(service.saved_mode().unwrap(), "balance");
    net.lock().unwrap().silent.clear();
    net.lock().unwrap().other_gateway = true;
    assert!(tick(4).is_empty());
    net.lock().unwrap().other_gateway = false;
    assert_eq!(tick(3), ["modify eth987"]);
    assert_eq!(
        net.lock().unwrap().hops,
        [("wlan987".to_string(), 3), ("eth987".to_string(), 2)]
    );
}
#[test]
fn failover_tick_stops_for_a_vpn_even_with_a_link_unplugged() {
    for unplugged in [false, true] {
        let dir = tempdir().unwrap();
        let (service, net) = multipath(dir.path());
        service.apply_balance(1, 1).unwrap();
        net.lock().unwrap().unplugged = unplugged;
        net.lock().unwrap().tunnel_default = true;
        let message = service
            .failover_tick(&mut backend::Failover::default())
            .unwrap();
        assert!(message.unwrap().contains("VPN"));
        assert!(net.lock().unwrap().hops.is_empty());
        assert_eq!(service.saved_mode().unwrap(), "system");
    }
}
#[test]
fn combining_waits_for_networkmanager_to_merge_the_route() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    // Two reads precede the modifies; the next three are polls that see no merged route.
    net.lock().unwrap().stale_reads = 5;
    service.apply_balance(1, 1).unwrap();
    assert_eq!(net.lock().unwrap().stale_reads, 0);
    assert_eq!(service.saved_mode().unwrap(), "balance");
}
#[test]
fn failover_tick_stops_once_the_hash_policy_is_reset() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    service.apply_balance(1, 1).unwrap();
    net.lock().unwrap().policy_reset = true;
    let message = service
        .failover_tick(&mut backend::Failover::default())
        .unwrap();
    assert!(message.unwrap().contains("Combine the links again"));
    assert!(net.lock().unwrap().hops.is_empty());
    assert_eq!(service.saved_mode().unwrap(), "system");
}
#[test]
fn legacy_metric_routes_are_still_recognised_when_stopping() {
    let dir = tempdir().unwrap();
    let (service, net) = multipath(dir.path());
    service.apply_balance(1, 1).unwrap();
    net.lock().unwrap().metric = 50;
    let rows = service.devices().unwrap();
    assert!(service.saved_balance_active(&rows).unwrap());
    // A route left behind by an earlier build must be reported, not ignored.
    net.lock().unwrap().unplugged = true;
    let runner = service.runner.clone();
    let mut stuck = Service::with_home(dir.path().to_owned());
    stuck.runner = Arc::new(move |cmd, args| {
        if args.ends_with(&["reapply", "eth987"]) {
            Err("not connected".into())
        } else {
            runner(cmd, args)
        }
    });
    assert!(stuck.stop_balance().unwrap_err().contains("eth987"));
}
#[test]
fn failover_drops_after_three_failures_and_restores_after_three_successes() {
    use backend::Step::{Drop, Keep, Restore};
    let mut state = backend::Failover::default();
    let both = [true, true];
    for _ in 0..2 {
        assert_eq!(
            backend::failover_steps(&mut state, both, [true, false], both),
            [Keep, Keep]
        );
    }
    assert_eq!(
        backend::failover_steps(&mut state, both, [true, false], both),
        [Keep, Drop]
    );
    let routed = [true, false];
    for _ in 0..2 {
        assert_eq!(
            backend::failover_steps(&mut state, both, both, routed),
            [Keep, Keep]
        );
    }
    assert_eq!(
        backend::failover_steps(&mut state, both, both, routed),
        [Keep, Restore]
    );
    // A disconnect drops at once, but never when neither link works.
    assert_eq!(
        backend::failover_steps(&mut state, [true, false], [true, false], both),
        [Keep, Drop]
    );
    for _ in 0..4 {
        assert_eq!(
            backend::failover_steps(&mut state, both, [false, false], both),
            [Keep, Keep]
        );
    }
}

#[test]
fn vpn_required_automatic_cannot_be_inferred_without_an_applied_marker() {
    let dir = tempdir().unwrap();
    let service = fixture(dir.path(), false);
    assert_eq!(service.active_profile().as_deref(), Some("Automatic"));
    service
        .update_profile("Automatic", "Automatic", "system", json!({}), true, false)
        .unwrap();
    assert_eq!(service.active_profile(), None);
    service.delete_profile("Automatic").unwrap();
    assert_eq!(service.active_profile(), None);
}
#[test]
fn renamed_keep_apps_profile_applies_without_clearing_assignments() {
    let dir = tempdir().unwrap();
    let mut service = fixture(dir.path(), false);
    service.runner = Arc::new(|program, args| {
        assert_eq!(program, "nmcli");
        match &args[2..] {
            ["-g", "UUID", "connection", "show"]
            | [
                "-t",
                "-f",
                "DEVICE,TYPE,STATE,CONNECTION",
                "device",
                "status",
            ] => Ok(String::new()),
            other => panic!("Unexpected {other:?}"),
        }
    });
    service.save_app_rule("game.desktop", "ethernet").unwrap();
    service
        .update_profile("Gaming", "Game Night", "wifi", json!({}), false, true)
        .unwrap();
    service.apply_profile("Game Night").unwrap();
    assert_eq!(service.app_rules(), json!({"game.desktop":"ethernet"}));
    assert_eq!(service.active_profile().as_deref(), Some("Game Night"));
    service
        .update_profile(
            "Game Night",
            "Game Night",
            "wifi",
            json!({"office.desktop":"wifi"}),
            false,
            false,
        )
        .unwrap();
    service.apply_profile("Game Night").unwrap();
    assert_eq!(service.app_rules(), json!({"office.desktop":"wifi"}));
}
#[test]
fn failed_profile_change_keeps_old_marker_and_app_assignments() {
    let dir = tempdir().unwrap();
    let mut service = fixture(dir.path(), false);
    service.save_app_rule("game.desktop", "ethernet").unwrap();
    service.save_profile("Previous", false).unwrap();
    service.runner = Arc::new(|_, args| {
        assert_eq!(args[2..], ["-g", "UUID", "connection", "show"]);
        Err("Denied".into())
    });
    assert!(
        service
            .apply_profile("Automatic")
            .unwrap_err()
            .contains("Denied")
    );
    assert_eq!(service.active_profile().as_deref(), Some("Previous"));
    assert_eq!(service.app_rules(), json!({"game.desktop":"ethernet"}));
}
#[test]
fn failed_runtime_balance_reapplies_the_two_devices_without_saving_a_preference() {
    let dir = tempdir().unwrap();
    let mut service = fixture(dir.path(), false);
    let restored = Arc::new(std::sync::Mutex::new(Vec::new()));
    let events = restored.clone();
    service.runner = Arc::new(move |program, args| {
        let reply = match (program, args) {
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.IP4-CONNECTIVITY",
                    "device",
                    "show",
                    _,
                ],
            ) => "4 (full)",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-t",
                    "-f",
                    "DEVICE,TYPE,STATE,CONNECTION",
                    "device",
                    "status",
                ],
            ) => "wlan987:wifi:connected:Wi-Fi\neth987:ethernet:connected:Wired",
            ("ip", ["-j", "-d", "link", "show"]) => "[]",
            ("ip", ["-j", "-4", "route", "show", "table", "all"]) => "[]",
            ("/usr/bin/pkexec", _) => "",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.CON-UUID",
                    "device",
                    "show",
                    dev,
                ],
            ) => dev,
            ("nmcli", ["--wait", "20", "-g", "IP4.GATEWAY", "device", "show", _]) => "192.0.2.1",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.route-table",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "254",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.never-default",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "no",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.routing-rules",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "device",
                    "modify",
                    _,
                    "+ipv4.routes",
                    "0.0.0.0/0 192.0.2.1 99 weight=1",
                ],
            ) => "",
            ("ip", ["-j", "-4", "route", "show", "default"]) => {
                r#"[{"metric":99,"nexthops":[{"dev":"other"},{"dev":"unrelated"}]}]"#
            }
            ("nmcli", ["--wait", "20", "device", "reapply", dev]) => {
                events.lock().unwrap().push(dev.to_string());
                ""
            }
            _ => panic!("Unexpected {program} {args:?}"),
        };
        Ok(reply.to_string())
    });
    assert!(service.apply("balance").unwrap_err().contains("reapplied"));
    assert_eq!(*restored.lock().unwrap(), ["wlan987", "eth987"]);
    assert!(!service.paths.state.join("preference.json").exists());
    let service = with_overrides(service, |_, args| {
        match args{
        ["-j","-4","route","show","default"]=>Some(Ok(r#"[{"metric":99,"nexthops":[{"dev":"wlan987","gateway":"192.0.2.1","weight":1},{"dev":"eth987","gateway":"192.0.2.1","weight":1}]}]"#.into())),
        _=>None}
    });
    service.apply("balance").unwrap();
    let saved = read_json(&service.paths.state.join("preference.json"), Value::Null).unwrap();
    assert_eq!(
        saved["balance_links"],
        json!([
            {"device":"wlan987","uuid":"wlan987","gateway":"192.0.2.1","weight":1},
            {"device":"eth987","uuid":"eth987","gateway":"192.0.2.1","weight":1}
        ])
    );
    let active = service.devices().unwrap();
    assert!(service.saved_balance_active(&active).unwrap());
    let reconnected = with_overrides(service, |_, args| match args {
        [
            "--wait",
            "20",
            "-g",
            "GENERAL.CON-UUID",
            "device",
            "show",
            "eth987",
        ] => Some(Ok("other-profile".into())),
        _ => None,
    });
    assert!(!reconnected.saved_balance_active(&active).unwrap());
}
#[test]
fn atomic_write_rejects_oversize_data_preserving_previous_contents() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let file = dir.path().join("apps.json");
    write_json(&file, &json!({"old":"wifi"})).unwrap();
    assert!(write_json(&file, &json!("x".repeat(MAX_OUTPUT))).is_err());
    assert_eq!(
        read_json(&file, Value::Null).unwrap(),
        json!({"old":"wifi"})
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
#[test]
fn command_timeout_and_output_limit_apply_to_non_networking_programs() {
    let t = Instant::now();
    assert!(
        run_with_timeout("/usr/bin/sleep", &["2"], Duration::from_millis(50))
            .unwrap_err()
            .contains("timed out")
    );
    assert!(t.elapsed() < Duration::from_secs(1));
    assert!(
        run("/usr/bin/head", &["-c", "1048577", "/dev/zero"])
            .unwrap_err()
            .contains("size limit")
    );
}
#[test]
fn invalid_rule_and_preference_files_remain_recoverable() {
    let dir = tempdir().unwrap();
    let service = fixture(dir.path(), false);
    fs::create_dir_all(&service.paths.config).unwrap();
    let file = service.paths.config.join("apps.json");
    fs::write(&file, r#"{"legacy":7}"#).unwrap();
    assert!(service.save_app_rule("new", "wifi").is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"legacy":7}"#);
    let file = service.paths.state.join("preference.json");
    fs::write(&file, r#"{"mode":17}"#).unwrap();
    assert!(service.apply("wifi").is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"mode":17}"#);
}
#[test]
fn failed_later_metric_edit_restores_preceding_profile() {
    let dir = tempdir().unwrap();
    let mut service = fixture(dir.path(), false);
    let stored = Arc::new(std::sync::Mutex::new([
        "300".to_string(),
        "400".to_string(),
    ]));
    let metrics = stored.clone();
    service.runner = Arc::new(move |_, args| match &args[2..] {
        ["-g", "UUID", "connection", "show"] => Ok("first\nsecond".into()),
        ["-g", "connection.type", "connection", "show", "uuid", _] => Ok("802-11-wireless".into()),
        ["-g", key, "connection", "show", "uuid", _] => {
            Ok(metrics.lock().unwrap()[if *key == "ipv4.route-metric" { 0 } else { 1 }].clone())
        }
        [
            "connection",
            "modify",
            "uuid",
            "first",
            "ipv4.route-metric",
            a,
            "ipv6.route-metric",
            b,
        ] => {
            *metrics.lock().unwrap() = [a.to_string(), b.to_string()];
            Ok(String::new())
        }
        ["connection", "modify", "uuid", "second", ..] => Err("Denied".into()),
        [
            "-t",
            "-f",
            "DEVICE,TYPE,STATE,CONNECTION",
            "device",
            "status",
        ] => Ok(String::new()),
        other => panic!("Unexpected {other:?}"),
    });
    assert!(service.apply("wifi").unwrap_err().contains("Denied"));
    assert_eq!(*stored.lock().unwrap(), ["300", "400"]);
    assert!(service.paths.state.join("original.json").exists());
    assert!(!service.paths.state.join("preference.json").exists());
}

fn with_overrides(
    mut service: Service,
    handler: impl Fn(&str, &[&str]) -> Option<Outcome<String>> + Send + Sync + 'static,
) -> Service {
    let fallback = service.runner.clone();
    service.runner =
        Arc::new(move |cmd, args| handler(cmd, args).unwrap_or_else(|| fallback(cmd, args)));
    service
}

#[test]
fn destination_specific_tunnel_cannot_satisfy_full_vpn_requirement() {
    let dir = tempdir().unwrap();
    let service = with_overrides(fixture(dir.path(), true), |_, args| match args {
        ["-j", "-4", "route", "get", "fibmatch", "1.1.1.1"] => {
            Some(Ok(r#"[{"dst":"1.1.1.1","dev":"wg0"}]"#.into()))
        }
        ["-j", "-4", "route", "get", "fibmatch", _] => {
            Some(Ok(r#"[{"dst":"default","dev":"wlan0"}]"#.into()))
        }
        ["--wait", "20", "-g", "UUID", "connection", "show"] => {
            Some(Err("BUG: network mutation planner reached".into()))
        }
        _ => None,
    });
    let snapshot = service.snapshot().unwrap();
    assert_ne!(snapshot["effective"]["vpn"], true);
    assert!(
        service
            .apply_profile("Work VPN")
            .unwrap_err()
            .contains("VPN")
    );
}
#[test]
fn split_defaults_cover_both_halves_for_this_policy() {
    let dir = tempdir().unwrap();
    let service = with_overrides(fixture(dir.path(), true), |_, args| {
        match args {
        ["-j","-4","route","show","table","all"]=>Some(Ok(r#"[{"dst":"0.0.0.0/1","dev":"wg0"},{"dst":"128.0.0.0/1","dev":"wg0"}]"#.into())),
        ["-j", "-4", "route", "get", "fibmatch", addr] => Some(Ok(
            json!([{"dst":if addr.parse::<std::net::Ipv4Addr>().unwrap().octets()[0]<128{"0.0.0.0/1"}else{"128.0.0.0/1"},"dev":"wg0"}])
                .to_string(),
        )),
        _ => None,
    }
    });
    assert_eq!(service.snapshot().unwrap()["effective"]["vpn"], true);
}
#[test]
fn narrow_policy_rule_does_not_make_vpn_a_general_default() {
    let dir = tempdir().unwrap();
    let service = with_overrides(fixture(dir.path(), true), |_, args| {
        match args {
        ["-j","-4","rule","show"]=>Some(Ok(r#"[{"dst":"1.1.1.1","table":123},{"dst":"149.112.112.112","table":123},{"table":"main"}]"#.into())),
        ["-j","-4","route","get","fibmatch",addr] if !matches!(*addr,"1.1.1.1"|"149.112.112.112")=>Some(Ok(r#"[{"dst":"default","dev":"wlan0"}]"#.into())),
        _=>None}
    });
    assert_ne!(service.snapshot().unwrap()["effective"]["vpn"], true);
}
#[test]
fn stale_and_legacy_balance_preferences_do_not_adopt_unrelated_ecmp() {
    let dir = tempdir().unwrap();
    let service = with_overrides(fixture(dir.path(), false), |_, args| match args {
        ["-j", "-4", "route", "show", "default"] => Some(Ok(
            r#"[{"metric":99,"nexthops":[{"dev":"other"},{"dev":"unrelated"}]}]"#.into(),
        )),
        _ => None,
    });
    let file = service.paths.state.join("preference.json");
    for pref in [
        json!({"mode":"balance"}),
        json!({"mode":"balance","balance_links":[{"device":"wlan0","uuid":"wifi-id","gateway":"192.168.1.1"},{"device":"enp3s0","uuid":"eth-id","gateway":"192.168.10.1"}]}),
    ] {
        write_json(&file, &pref).unwrap();
        assert_eq!(service.snapshot().unwrap()["mode"], "system");
    }
}
#[test]
fn connected_lan_with_gateway_but_no_internet_cannot_balance() {
    let dir = tempdir().unwrap();
    let mut service = fixture(dir.path(), false);
    service.runner = Arc::new(|program, args| {
        let result = match (program, args) {
            ("ip", ["-j", "-d", "link", "show"]) => "[]",
            ("ip", ["-j", "-4", "route", "show", "table", "all"]) => "[]",
            ("nmcli", ["--wait", "20", "-t", "-f", _, "device", "status"]) => {
                "wlan987:wifi:connected:Wi-Fi\neth987:ethernet:connected:LAN"
            }
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.IP4-CONNECTIVITY",
                    "device",
                    "show",
                    "wlan987",
                ],
            ) => "4 (full)",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.IP4-CONNECTIVITY",
                    "device",
                    "show",
                    "eth987",
                ],
            ) => "1 (none)",
            ("nmcli", ["--wait", "20", "-g", "IP4.GATEWAY", "device", "show", _]) => "192.0.2.1",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "GENERAL.CON-UUID",
                    "device",
                    "show",
                    dev,
                ],
            ) => dev,
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.route-table",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "254",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.never-default",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "no",
            (
                "nmcli",
                [
                    "--wait",
                    "20",
                    "-g",
                    "ipv4.routing-rules",
                    "connection",
                    "show",
                    "uuid",
                    _,
                ],
            ) => "",
            _ => panic!("Must reject LAN before routing {program} {args:?}"),
        };
        Ok(result.into())
    });
    let error = service.apply("balance").unwrap_err();
    assert!(error.contains("eth987"));
    assert!(!service.paths.state.join("preference.json").exists());
}
#[test]
fn late_commit_and_status_failures_restore_files_metrics_and_active_device() {
    use std::sync::Mutex;
    for fault in ["marker", "preference", "status"] {
        let dir = tempdir().unwrap();
        let mut service = fixture(dir.path(), false);
        write_json(
            &service.paths.state.join("preference.json"),
            &json!({"mode":"wifi"}),
        )
        .unwrap();
        write_json(
            &service.paths.state.join("original.json"),
            &json!({"id":["-1","-1"]}),
        )
        .unwrap();
        service.save_app_rule("game.desktop", "ethernet").unwrap();
        let metrics = Arc::new(Mutex::new(["100".to_owned(), "100".to_owned()]));
        let reapplied = Arc::new(Mutex::new(Vec::new()));
        let events = reapplied.clone();
        let observed = metrics.clone();
        let paths = service.paths.clone();
        let mutator = std::sync::atomic::AtomicBool::new(false);
        service.runner = Arc::new(move |_, args| {
            match &args[2..] {
                ["-g", "UUID", "connection", "show"] => Ok("id".into()),
                ["-g", "connection.type", "connection", "show", "uuid", "id"] => {
                    Ok("802-11-wireless".into())
                }
                ["-g", p, "connection", "show", "uuid", "id"] => {
                    Ok(observed.lock().unwrap()[usize::from(*p == "ipv6.route-metric")].clone())
                }
                [
                    "connection",
                    "modify",
                    "uuid",
                    "id",
                    "ipv4.route-metric",
                    a,
                    "ipv6.route-metric",
                    b,
                ] => {
                    *observed.lock().unwrap() = [a.to_string(), b.to_string()];
                    if !mutator.swap(true, Ordering::SeqCst) && fault != "status" {
                        let target = if fault == "marker" {
                            paths.config.join("active-profile.json")
                        } else {
                            paths.state.join("preference.json")
                        };
                        // Real filesystem fault: a non-writable destination appearing after staging.
                        if target.exists() {
                            fs::rename(&target, target.with_extension("before")).unwrap();
                        }
                        fs::create_dir(&target).unwrap();
                    }
                    Ok(String::new())
                }
                ["-t", "-f", _, "device", "status"] => {
                    if fault == "status" && observed.lock().unwrap()[0] == "-1" {
                        Err("status query failed after modify".into())
                    } else {
                        Ok("wlan987:wifi:connected:Home".into())
                    }
                }
                ["device", "reapply", "wlan987"] => {
                    events
                        .lock()
                        .unwrap()
                        .push(observed.lock().unwrap()[0].clone());
                    Ok(String::new())
                }
                other => panic!("unexpected {other:?}"),
            }
        });
        assert!(service.apply_profile("Automatic").is_err(), "fault {fault}");
        assert_eq!(*metrics.lock().unwrap(), ["100", "100"], "fault {fault}");
        assert_eq!(
            service.app_rules(),
            json!({"game.desktop":"ethernet"}),
            "fault {fault}"
        );
        assert_eq!(
            reapplied.lock().unwrap().last().map(String::as_str),
            Some("100"),
            "fault {fault}"
        );
        if fault != "preference" {
            assert_eq!(service.saved_mode().unwrap(), "wifi");
        }
        assert!(service.paths.state.join("original.json").is_file());
    }
}

#[test]
fn public_quarters_leaving_tunnel_reject_work_vpn_before_metric_plan() {
    let dir = tempdir().unwrap();
    let service = with_overrides(fixture(dir.path(), true), |_, args| {
        match args {
        ["-j","-4","route","show","table","all"]=>Some(Ok(r#"[{"dst":"default","dev":"wg0"},{"dst":"64.0.0.0/2","dev":"wlan0"},{"dst":"192.0.0.0/2","dev":"wlan0"}]"#.into())),
        ["-j","-4","route","get","fibmatch",addr]=>{
            let first=addr.parse::<std::net::Ipv4Addr>().unwrap().octets()[0];
            let route=match first{64..=127=>json!({"dev":"wlan0","dst":"64.0.0.0/2"}),192..=255=>json!({"dev":"wlan0","dst":"192.0.0.0/2"}),_=>json!({"dev":"wg0","dst":"default"})};
            Some(Ok(json!([route]).to_string()))
        }
        ["--wait","20","-g","UUID","connection","show"]=>Some(Err("BUG: reached mutation planner".into())),
        _=>None}
    });
    assert_ne!(service.snapshot().unwrap()["effective"]["vpn"], true);
    assert!(
        service
            .apply_profile("Work VPN")
            .unwrap_err()
            .contains("VPN")
    );
}
#[test]
fn partitioned_coverage_allows_only_verified_single_peer_and_lan_exceptions() {
    let dir = tempdir().unwrap();
    for host in ["203.0.113.8", "203.0.113.9"] {
        let service = with_overrides(fixture(dir.path(), true), move |_, args| match args {
            ["-j", "-4", "route", "show", "table", "all"] => {
                Some(Ok(json!([{"dst":"default","table":51820,"dev":"wg0"},
                {"dst":"192.168.10.0/24","dev":"enp3s0"},{"dst":host,"dev":"wlan0"}])
                .to_string()))
            }
            ["-j", "-4", "route", "get", "fibmatch", addr] if *addr == host => {
                Some(Ok(json!([{"dst":host,"dev":"wlan0"}]).to_string()))
            }
            _ => None,
        });
        assert_eq!(
            service.snapshot().unwrap()["effective"]["vpn"],
            if host == "203.0.113.8" {
                json!(true)
            } else {
                Value::Null
            }
        );
    }
}
#[test]
fn reapply_failure_is_an_error_and_restores_verified_previous_runtime_balance() {
    use std::sync::Mutex;
    for (previous_balance, deny_recovery, changed_gateway) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let dir = tempdir().unwrap();
        let mut service = fixture(dir.path(), false);
        let hops = Arc::new(Mutex::new(if previous_balance {
            vec!["wlan987".to_string(), "eth987".to_string()]
        } else {
            vec![]
        }));
        let runtime = hops.clone();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let steps = count.clone();
        let metrics = Arc::new(Mutex::new(["200".to_string(), "200".to_string()]));
        let stored = metrics.clone();
        let pref = json!({"mode":"balance","balance_links":[{"device":"wlan987","uuid":"w","gateway":"192.168.1.1","weight":1},{"device":"eth987","uuid":"e","gateway":"192.168.10.1","weight":4}]});
        if previous_balance {
            write_json(&service.paths.state.join("preference.json"), &pref).unwrap();
        }
        service.runner = Arc::new(move |cmd, args| {
            if cmd == "ip" {
                match args {
                    ["-j", "-d", "link", "show"]
                    | ["-j", "-4", "route", "show", "table", "all"] => {
                        return Ok("[]".into());
                    }
                    ["-j", "-4", "route", "show", "default"] => {
                        let next=runtime.lock().unwrap().iter().map(|dev|json!({"dev":dev,"gateway":if dev=="eth987"{"192.168.10.1"}else{"192.168.1.1"},"weight":if dev=="eth987"{4}else{1}})).collect::<Vec<_>>();
                        return Ok(json!([{"metric":99,"nexthops":next}]).to_string());
                    }
                    _ => panic!("Unexpected {args:?}"),
                }
            }
            let out = match &args[2..] {
                ["-g", "UUID", "connection", "show"] => "w",
                ["-g", "connection.type", "connection", "show", "uuid", "w"] => "802-11-wireless",
                [
                    "-g",
                    key @ ("ipv4.route-metric" | "ipv6.route-metric"),
                    "connection",
                    "show",
                    "uuid",
                    "w",
                ] => {
                    return Ok(
                        stored.lock().unwrap()[usize::from(*key == "ipv6.route-metric")].clone(),
                    );
                }
                [
                    "connection",
                    "modify",
                    "uuid",
                    "w",
                    "ipv4.route-metric",
                    a,
                    "ipv6.route-metric",
                    b,
                ] => {
                    *stored.lock().unwrap() = [a.to_string(), b.to_string()];
                    ""
                }
                ["-t", "-f", _, "device", "status"] => {
                    "wlan987:wifi:connected:Wi-Fi\neth987:ethernet:connected:LAN"
                }
                ["device", "reapply", dev] => {
                    runtime.lock().unwrap().retain(|n| n != dev);
                    if steps.fetch_add(1, Ordering::SeqCst) == 0 || deny_recovery {
                        return Err("reapply denied".into());
                    }
                    ""
                }
                ["-g", "GENERAL.CON-UUID", "device", "show", dev] => {
                    if *dev == "eth987" {
                        "e"
                    } else {
                        "w"
                    }
                }
                ["-g", "IP4.GATEWAY", "device", "show", dev] => {
                    if *dev == "eth987" && changed_gateway && steps.load(Ordering::SeqCst) > 0 {
                        "192.168.10.2"
                    } else if *dev == "eth987" {
                        "192.168.10.1"
                    } else {
                        "192.168.1.1"
                    }
                }
                ["-g", "GENERAL.IP4-CONNECTIVITY", "device", "show", _] => "4 (full)",
                ["-g", "ipv4.route-table", "connection", "show", "uuid", _] => "254",
                ["-g", "ipv4.never-default", "connection", "show", "uuid", _] => "no",
                ["-g", "ipv4.routing-rules", "connection", "show", "uuid", _] => "",
                ["device", "modify", dev, "+ipv4.routes", route] => {
                    let share = if *dev == "eth987" { 4 } else { 1 };
                    assert!(route.ends_with(&format!("weight={share}")), "{route}");
                    runtime.lock().unwrap().push(dev.to_string());
                    ""
                }
                _ => panic!("unexpected {args:?}"),
            };
            Ok(out.into())
        });
        let error = service.apply("wifi").unwrap_err();
        assert_eq!(*metrics.lock().unwrap(), ["200", "200"]);
        if deny_recovery {
            assert!(error.contains("Recovery needs attention"));
        }
        if previous_balance && !changed_gateway {
            assert!(
                service
                    .saved_balance_active(&service.devices().unwrap())
                    .unwrap()
            );
        }
        if changed_gateway {
            assert!(error.contains("runtime balance"), "{error}");
            let record = fs::read_dir(&service.paths.state)
                .unwrap()
                .flatten()
                .find(|f| {
                    f.file_name()
                        .to_string_lossy()
                        .starts_with("metric-recovery")
                })
                .unwrap();
            assert_eq!(
                read_json(&record.path(), Value::Null).unwrap()["balance_links"],
                pref["balance_links"]
            );
        }
    }
}
#[test]
fn shared_egress_proof_bounds_work_and_supports_normal_wireguard_policy() {
    let wg_rules = json!([{"priority":0,"table":"local","src":"all"},
        {"priority":32764,"src":"all","table":"main","suppress_prefixlength":0},
        {"priority":32765,"not":true,"src":"all","fwmark":"0xca6c","table":51820},
        {"priority":32766,"src":"all","table":"main"}]);
    let defaults = json!([{"dst":"default","dev":"wg0","table":51820},{"dst":"default","dev":"wlan0","table":"main"}]);
    for scenario in [
        "normal",
        "too_many_regions",
        "port_policy",
        "changing_tables",
    ] {
        let mut routes = defaults.as_array().unwrap().clone();
        if scenario == "too_many_regions" {
            for n in 1..120 {
                routes.push(json!({"dst":format!("64.8.1.{n}"),"dev":"wg0"}));
            }
        }
        let mut lookups = 0;
        let mut reads = 0;
        let result = verify_ipv4_egress("wg0", None, |args| match args {
            ["-j", "-4", "rule", "show"] if scenario == "port_policy" => {
                Ok(vec![json!({"table":51820,"dport":443})])
            }
            ["-j", "-4", "rule", "show"] => Ok(wg_rules.as_array().unwrap().clone()),
            ["-j", "-4", "route", "show", "table", "all"] => {
                reads += 1;
                if scenario == "changing_tables" && reads > 1 {
                    return Ok(vec![json!({"dst":"default","dev":"wlan0"})]);
                }
                Ok(routes.clone())
            }
            ["-j", "-4", "route", "get", "fibmatch", _] => {
                lookups += 1;
                Ok(vec![json!({"dst":"default","dev":"wg0","table":51820})])
            }
            _ => panic!("Unexpected {args:?}"),
        })
        .unwrap();
        assert_eq!(result, scenario == "normal");
        if matches!(scenario, "port_policy" | "too_many_regions") {
            assert_eq!(lookups, 0);
        }
    }
}

#[test]
fn public_host_address_is_exempt_only_when_effective_fib_delivers_that_singleton_locally() {
    let local =
        json!({"dst":"198.51.100.20","dev":"eth0","table":"local","type":"local","scope":"host"});
    let outgoing = json!({"dst":"198.51.100.20","dev":"eth0","type":"unicast","scope":"link"});
    let default = json!({"dst":"default","dev":"tun0"});
    for (selected, expected) in [
        (local.clone(), true),
        (outgoing.clone(), false),
        (
            json!({"dst":"198.51.100.20","dev":"eth0","type":"local","scope":"link"}),
            false,
        ),
        (
            json!({"dst":"198.51.100.0/24","dev":"lo","type":"local","scope":"host"}),
            false,
        ),
    ] {
        let verdict = verify_ipv4_egress("tun0", None, |args| match args {
            ["-j", "-4", "rule", "show"] => {
                Ok(vec![json!({"table":"local"}), json!({"table":"main"})])
            }
            ["-j", "-4", "route", "show", "table", "all"] => {
                Ok(vec![default.clone(), local.clone(), outgoing.clone()])
            }
            ["-j", "-4", "route", "get", "fibmatch", "198.51.100.20"] => Ok(vec![selected.clone()]),
            ["-j", "-4", "route", "get", "fibmatch", _] => Ok(vec![default.clone()]),
            _ => panic!("Unexpected {args:?}"),
        })
        .unwrap();
        assert_eq!(verdict, expected, "{selected}");
    }
}

#[test]
fn physical_only_snapshot_verifies_all_public_egress_and_exports_uncertainty() {
    for case in ["direct", "uid", "mixed", "multipath"] {
        let home = tempdir().unwrap();
        let s = with_overrides(fixture(home.path(), false), move |_, args| match args {
            ["--wait", "20", "-t", "-f", _, "device", "status"] => {
                Some(Ok("wlan0:wifi:connected:Example".into()))
            }
            ["-j", "-d", "link", "show"] => Some(Ok("[]".into())),
            ["-j", "-4", "rule", "show"] if case == "uid" => Some(Ok(
                json!([{"table":"main","uidrange":"1000-1000"}]).to_string(),
            )),
            ["-j", "-4", "route", "show", "table", "all"] if case == "mixed" => Some(Ok(
                json!([{"dst":"default","dev":"wlan0"},{"dst":"64.0.0.0/2","dev":"eth0"}])
                    .to_string(),
            )),
            ["-j", "-4", "route", "get", "fibmatch", addr]
                if case == "mixed"
                    && (64..128)
                        .contains(&addr.parse::<std::net::Ipv4Addr>().unwrap().octets()[0]) =>
            {
                Some(Ok(json!([{"dst":"64.0.0.0/2","dev":"eth0"}]).to_string()))
            }
            ["-j", "-4", "route", "get", "fibmatch", _] if case == "multipath" => Some(Ok(
                json!([{"dst":"default","nexthops":[{"dev":"wlan0"},{"dev":"eth0"}]}]).to_string(),
            )),
            _ => None,
        });
        let snapshot = s.snapshot().unwrap();
        let effective = &snapshot["effective"];
        let report: Value = serde_json::from_str(&s.diagnostics(&snapshot)).unwrap();
        if case == "direct" {
            assert_eq!(effective["physical_device"], "wlan0");
            assert_eq!(report["effective_vpn"], false);
        } else {
            assert!(effective["device"].is_null(), "{case}: {effective}");
            assert!(effective["physical_device"].is_null());
            assert!(effective["vpn"].is_null());
            assert!(
                snapshot["observation_warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w.as_str().unwrap().contains("unverified"))
            );
            assert!(report["effective_vpn"].is_null());
            assert!(s.apply_profile("Work VPN").unwrap_err().contains("VPN"));
        }
    }
}

#[test]
fn vpn_host_observation_with_namespace_rule_preserves_full_tunnel_and_rejects_unknown_selectors() {
    for (rule, expected) in [
        (
            json!({"priority":90,"src":"all","iif":"rs12","table":30099}),
            Some(true),
        ),
        (
            json!({"priority":90,"iif":"lo","uidrange":"1000-1000","table":30099}),
            None,
        ),
        (
            json!({"priority":90,"iif":"rs12","uidrange":"1000-1000","table":30099}),
            None,
        ),
        (
            json!({"priority":90,"not":true,"iif":"rs12","table":30099}),
            None,
        ),
    ] {
        let home = tempdir().unwrap();
        let s = with_overrides(fixture(home.path(), true), move |_, args| {
            (args == ["-j", "-4", "rule", "show"])
                .then(|| Ok(json!([{"table":"local"},rule,{"table":"main"}]).to_string()))
        });
        assert_eq!(
            s.snapshot().unwrap()["effective"]["vpn"].as_bool(),
            expected
        );
    }
}

#[test]
fn save_setup_preserves_damaged_marker_and_profile_collection() {
    check_damaged_marker(true);
}
#[test]
fn rename_preserves_damaged_marker_and_profile_collection() {
    check_damaged_marker(false);
}
fn check_damaged_marker(save: bool) {
    let dir = tempdir().unwrap();
    let service = fixture(dir.path(), false);
    service.save_profile("Before", false).unwrap();
    let profile = service.paths.config.join("profiles.json");
    let marker = service.paths.config.join("active-profile.json");
    let before = fs::read(&profile).unwrap();
    let original_marker = fs::read(&marker).unwrap();
    fs::write(&marker, b"{x").unwrap();
    let change = || {
        if save {
            service.save_profile("After", true)
        } else {
            service.update_profile("Before", "After", "system", json!({}), false, false)
        }
    };
    assert!(change().is_err());
    assert_eq!(fs::read(&profile).unwrap(), before);
    assert_eq!(fs::read(&marker).unwrap(), b"{x");
    fs::write(&marker, original_marker).unwrap();
    change().unwrap();
    assert_eq!(service.active_profile().as_deref(), Some("After"));
}

pub(crate) fn fifo_rejected_without_writer(test: impl FnOnce(&Path) -> bool + Send + 'static) {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc};
    let temp = tempdir().unwrap();
    let path = temp.path().join("fifo");
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    let (tx, rx) = mpsc::channel();
    let input = path.clone();
    let worker = thread::spawn(move || {
        let _ = tx.send(test(&input));
    });
    let outcome = rx.recv_timeout(Duration::from_secs(1));
    if outcome.is_err() {
        // Release a regressed blocking reader so the failing fixture can exit.
        let _ = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path);
    }
    assert_eq!(outcome, Ok(true));
    worker.join().unwrap();
}
#[test]
fn settings_fifo_is_promptly_rejected() {
    fifo_rejected_without_writer(|p| read_json(p, Value::Null).is_err());
}

thread_local! {
    static FAIL_PUBLICATION: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}
pub(crate) fn remove_staged_file_on_fault(destination: &Path, staged: &Path) {
    FAIL_PUBLICATION.with_borrow_mut(|path| {
        if path.as_deref() == Some(destination) {
            path.take();
            fs::remove_file(staged).unwrap();
        }
    });
}
#[test]
fn save_setup_recovers_both_files_after_late_marker_publication_failure() {
    check_late_profile_publication(true);
}
#[test]
fn rename_recovers_both_files_after_late_marker_publication_failure() {
    check_late_profile_publication(false);
}
fn check_late_profile_publication(save: bool) {
    let dir = tempdir().unwrap();
    let service = fixture(dir.path(), false);
    service.save_profile("Before", false).unwrap();
    let profile = service.paths.config.join("profiles.json");
    let marker = service.paths.config.join("active-profile.json");
    let before = fs::read(&profile).unwrap();
    let original_marker = fs::read(&marker).unwrap();
    FAIL_PUBLICATION.set(Some(marker.clone()));
    let change = || {
        if save {
            service.save_profile("After", true)
        } else {
            service.update_profile("Before", "After", "system", json!({}), false, false)
        }
    };
    assert!(change().is_err());
    assert_eq!(fs::read(&profile).unwrap(), before);
    assert_eq!(fs::read(&marker).unwrap(), original_marker);
    change().unwrap();
    assert_eq!(service.active_profile().as_deref(), Some("After"));
}
