use super::*;
use crate::network::{field, is_tunnel, physical, tunnel};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

const HELPER: &str = "/usr/local/libexec/route-switcher-netns";
const VPN_BLOCK: &str = "A VPN is carrying your internet traffic. Disconnect it to combine links.";
const PING_TARGET: &str = "1.1.1.1";
const FAILOVER_LIMIT: u8 = 3;
/// Above NetworkManager's default VPN metric (50), so a VPN route always wins.
const BALANCE_METRIC: u32 = 99;
/// Used by earlier builds; still recognised when stopping or restoring.
const LEGACY_METRIC: u32 = 50;
/// NetworkManager applies `device modify` asynchronously: 50 x 100 ms.
const APPLY_POLLS: u8 = 50;
const APPLY_POLL_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
const HASH_POLICY: &str = "/proc/sys/net/ipv4/fib_multipath_hash_policy";

fn default_weight() -> u8 {
    1
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct BalanceLink {
    device: String,
    uuid: String,
    gateway: Ipv4Addr,
    #[serde(default = "default_weight")]
    weight: u8,
}

/// Ping history of the two saved links, kept between failover ticks.
#[derive(Default, Clone, Copy)]
pub struct Failover([LinkHealth; 2]);
#[derive(Default, Clone, Copy)]
struct LinkHealth {
    failures: u8,
    successes: u8,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    #[default]
    Keep,
    Drop,
    Restore,
}
pub(crate) fn failover_steps(
    state: &mut Failover,
    connected: [bool; 2],
    ping: [bool; 2],
    routed: [bool; 2],
) -> [Step; 2] {
    let up = [connected[0] && ping[0], connected[1] && ping[1]];
    for (i, health) in state.0.iter_mut().enumerate() {
        if up[i] {
            health.failures = 0;
            health.successes = health.successes.saturating_add(1).min(FAILOVER_LIMIT);
        } else {
            health.successes = 0;
            health.failures = if connected[i] {
                health.failures.saturating_add(1).min(FAILOVER_LIMIT)
            } else {
                FAILOVER_LIMIT
            };
        }
    }
    let mut steps = [Step::Keep; 2];
    if !up[0] && !up[1] {
        return steps;
    }
    for (i, health) in state.0.iter().enumerate() {
        if health.failures >= FAILOVER_LIMIT && routed[i] {
            steps[i] = Step::Drop;
        } else if health.successes >= FAILOVER_LIMIT && !routed[i] {
            steps[i] = Step::Restore;
        }
    }
    steps
}
/// Whether `dev` currently has a hop in a combined default route.
fn has_balance_route(routes: &[Value], dev: &str) -> bool {
    let combined = |r: &&Value| r["metric"] == BALANCE_METRIC || r["metric"] == LEGACY_METRIC;
    routes.iter().filter(combined).any(|route| {
        route["dev"] == dev
            || route["nexthops"]
                .as_array()
                .is_some_and(|hops| hops.iter().any(|hop| hop["dev"] == dev))
    })
}

pub(crate) fn balance_candidates(rows: &[Value]) -> Outcome<Vec<Value>> {
    ["wifi", "ethernet"]
        .iter()
        .map(|kind| {
            let mut active = rows.iter().filter(|r| {
                r["type"] == *kind && r["state"] == "connected" && r["carrier"] != false
            });
            match (active.next(), active.next()) {
                (Some(row), None) => Ok(row.clone()),
                _ => Err(
                    "Connect exactly one Wi-Fi and Ethernet interface before combining links."
                        .into(),
                ),
            }
        })
        .collect()
}
pub(crate) fn balance_route(raw: &str, weight: u8) -> Outcome<String> {
    check_weight(weight)?;
    let gateway = raw
        .parse::<Ipv4Addr>()
        .map_err(|_| "A usable IPv4 gateway is required")?;
    if gateway.is_unspecified()
        || gateway.is_multicast()
        || gateway.is_loopback()
        || gateway.is_broadcast()
    {
        return Err("A usable IPv4 gateway is required".into());
    }
    Ok(format!(
        "0.0.0.0/0 {gateway} {BALANCE_METRIC} weight={weight}"
    ))
}
fn check_weight(weight: u8) -> Outcome<()> {
    if (1..=10).contains(&weight) {
        Ok(())
    } else {
        Err("A link share must be between 1 and 10".into())
    }
}
fn saved_metrics(value: &Value) -> Outcome<[String; 2]> {
    let values = value
        .as_array()
        .filter(|v| v.len() == 2)
        .ok_or("Invalid route metric backup")?;
    let metric = |v: &Value| {
        v.as_str()
            .filter(|s| {
                s.parse::<i64>()
                    .is_ok_and(|n| (-1..=u32::MAX as i64).contains(&n))
            })
            .map(str::to_owned)
            .ok_or_else(|| String::from("Invalid saved route metric"))
    };
    Ok([metric(&values[0])?, metric(&values[1])?])
}
impl Service {
    fn reapply(&self, rows: &[Value]) -> Vec<String> {
        rows.iter()
            .filter(|r| physical(field(r, "type")) && field(r, "state").starts_with("connected"))
            .filter_map(|row| {
                let dev = field(row, "device");
                self.nm(&["device", "reapply", dev])
                    .err()
                    .map(|e| format!("{dev}: {e}"))
            })
            .collect()
    }
    fn checked_links(&self) -> Outcome<Vec<Value>> {
        let rows = self.devices()?;
        let selected = balance_candidates(&rows)?;
        if self.vpn_routed(&rows)? {
            return Err(VPN_BLOCK.into());
        }
        Ok(selected)
    }
    /// True only when a default (or half-default) route leaves through a tunnel, so an idle
    /// private network such as Tailscale is allowed while full VPNs and exit nodes are not.
    pub(crate) fn vpn_routed(&self, rows: &[Value]) -> Outcome<bool> {
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "table", "all"])?;
        // A live kernel tunnel can be managed outside NetworkManager.
        let links = self.ip_rows(&["-j", "-d", "link", "show"])?;
        let tunnelled = |dev: &str| {
            rows.iter().any(|r| r["device"] == dev && is_tunnel(r))
                || links.iter().any(|link| {
                    link["ifname"] == dev && tunnel(field(&link["linkinfo"], "info_kind"))
                })
        };
        Ok(routes
            .iter()
            .filter(|r| {
                matches!(
                    field(r, "dst"),
                    "default" | "0.0.0.0/0" | "0.0.0.0/1" | "128.0.0.0/1"
                )
            })
            .any(|route| {
                tunnelled(field(route, "dev"))
                    || route["nexthops"]
                        .as_array()
                        .is_some_and(|hops| hops.iter().any(|h| tunnelled(field(h, "dev"))))
            }))
    }
    fn balance_active(&self, expected: &[BalanceLink]) -> Outcome<bool> {
        self.balance_active_at(expected, BALANCE_METRIC)
    }
    fn balance_active_at(&self, expected: &[BalanceLink], metric: u32) -> Outcome<bool> {
        if expected.len() != 2 || expected[0].device == expected[1].device {
            return Ok(false);
        }
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "default"])?;
        Ok(routes.iter().any(|route| {
            let Some(hops) = route["nexthops"].as_array() else {
                return false;
            };
            route["metric"] == metric
                && hops.len() == expected.len()
                && expected.iter().all(|link| {
                    hops.iter().any(|hop| {
                        hop["dev"] == link.device
                            && hop["gateway"] == link.gateway.to_string()
                            && hop.get("weight").and_then(Value::as_u64).unwrap_or(1)
                                == u64::from(link.weight)
                    })
                })
        }))
    }
    pub(crate) fn saved_balance_active(&self, rows: &[Value]) -> Outcome<bool> {
        let links = self.read_balance_links()?;
        self.links_active(&links, rows)
    }
    fn read_balance_links(&self) -> Outcome<Vec<BalanceLink>> {
        let saved = read_json(&self.paths.state.join("preference.json"), Value::Null)?;
        Ok(serde_json::from_value(saved["balance_links"].clone()).unwrap_or_default())
    }
    fn links_active(&self, links: &[BalanceLink], rows: &[Value]) -> Outcome<bool> {
        if !self.balance_active(links)? && !self.balance_active_at(links, LEGACY_METRIC)? {
            return Ok(false);
        }
        for (link, kind) in links.iter().zip(["wifi", "ethernet"]) {
            if !rows.iter().any(|r| {
                r["device"] == link.device
                    && r["type"] == kind
                    && r["state"] == "connected"
                    && r["carrier"] != false
            }) || self.nm(&["-g", "GENERAL.CON-UUID", "device", "show", &link.device])?
                != link.uuid
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn balance(&self, restore: Option<&[BalanceLink]>, weights: [u8; 2]) -> Outcome<String> {
        // A rollback must reproduce the saved shares exactly.
        let weights = match restore {
            Some([first, second]) => [first.weight, second.weight],
            _ => weights,
        };
        let rows = self.checked_links()?;
        let mut plan = Vec::new();
        for (row, weight) in rows.iter().zip(weights) {
            let dev = field(row, "device");
            let connectivity =
                self.nm(&["-g", "GENERAL.IP4-CONNECTIVITY", "device", "show", dev])?;
            if connectivity.split_ascii_whitespace().next() != Some("4") {
                return Err(format!(
                    "{dev} does not have confirmed IPv4 Internet connectivity. Local balancing was not applied."
                ));
            }
            let gw = self.nm(&["-g", "IP4.GATEWAY", "device", "show", dev])?;
            let route = balance_route(gw.lines().next().unwrap_or(""), weight)?;
            let uuid = self.nm(&["-g", "GENERAL.CON-UUID", "device", "show", dev])?;
            let get = |key| self.nm(&["-g", key, "connection", "show", "uuid", &uuid]);
            let table = get("ipv4.route-table")?;
            let never = get("ipv4.never-default")?;
            let rules = get("ipv4.routing-rules")?;
            if !matches!(table.as_str(), "0" | "254") || never != "no" || !rules.is_empty() {
                return Err(format!(
                    "{dev} has custom routing restrictions. Local balancing was not applied."
                ));
            }
            plan.push((
                BalanceLink {
                    device: dev.into(),
                    uuid,
                    gateway: gw.lines().next().unwrap().parse().map_err(err)?,
                    weight,
                },
                route,
            ));
        }
        // Asked before the recheck, which then also covers time spent at the password prompt.
        // A rollback runs in the same boot, where the policy is already set.
        if restore.is_none() {
            self.command("/usr/bin/pkexec", &[HELPER, "--multipath", "on"])?;
        }
        let current = self.checked_links()?;
        if current
            .iter()
            .zip(&rows)
            .any(|(a, b)| a["device"] != b["device"] || a["connection"] != b["connection"])
        {
            return Err("The active interfaces changed during setup.".into());
        }
        let (expected, routes): (Vec<_>, Vec<_>) = plan.into_iter().unzip();
        if restore.is_some_and(|previous| previous != expected.as_slice()) {
            return Err(
                "The interfaces, active connections or gateways changed since balancing.".into(),
            );
        }
        let apply: Outcome<()> = (|| {
            for (link, route) in expected.iter().zip(&routes) {
                let dev = &link.device;
                if self.nm(&["-g", "GENERAL.CON-UUID", "device", "show", dev])? != link.uuid {
                    return Err("The active connection changed during setup.".into());
                }
                // `+ipv4.routes` appends, so an earlier share has to be cleared first.
                let live = self.ip_rows(&["-j", "-4", "route", "show", "default"])?;
                if has_balance_route(&live, dev) {
                    self.nm(&["device", "reapply", dev])?;
                }
                self.nm(&["device", "modify", dev, "+ipv4.routes", route])?;
            }
            let mut polls = 1;
            while !self.balance_active(&expected)? {
                if polls == APPLY_POLLS {
                    return Err("NetworkManager did not produce the combined IPv4 route.".into());
                }
                polls += 1;
                std::thread::sleep(APPLY_POLL_DELAY);
            }
            if restore.is_none() {
                write_json(
                    &self.paths.state.join("preference.json"),
                    &json!({"mode":"balance","balance_links":expected}),
                )?;
            }
            Ok(())
        })();
        if let Err(e) = apply {
            let failures = self.reapply(&rows);
            let recovery = if failures.is_empty() {
                "Previous profile settings reapplied.".to_string()
            } else {
                format!("Recovery needs attention: {}", failures.join("; "))
            };
            return Err(format!("{e} {recovery}"));
        }
        Ok("Wi-Fi and Ethernet are combined. A failed link is skipped while Route Switcher is running. IPv6 is unchanged.".into())
    }
    pub fn apply_balance(&self, wifi: u8, ethernet: u8) -> Outcome<String> {
        check_weight(wifi)?;
        check_weight(ethernet)?;
        let _lock = self.lock()?;
        self.balance(None, [wifi, ethernet])
    }
    pub fn stop_balance(&self) -> Outcome<String> {
        let _lock = self.lock()?;
        self.stop_balance_locked()
    }
    fn stop_balance_locked(&self) -> Outcome<String> {
        // Reapplying an unplugged link fails harmlessly, so judge by the routes left behind.
        let errors = self
            .read_balance_links()?
            .iter()
            .filter_map(|link| {
                self.nm(&["device", "reapply", &link.device])
                    .err()
                    .map(|e| (link.device.clone(), e))
            })
            .collect::<Vec<_>>();
        write_json(
            &self.paths.state.join("preference.json"),
            &json!({"mode":"system"}),
        )?;
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "default"]);
        let failures = errors
            .into_iter()
            .filter(|(dev, _)| routes.as_ref().map_or(true, |r| has_balance_route(r, dev)))
            .map(|(dev, e)| format!("{dev}: {e}"))
            .collect::<Vec<_>>();
        if failures.is_empty() {
            Ok("Stopped combining Wi-Fi and Ethernet.".into())
        } else {
            Err(format!(
                "Stopped combining, but a link could not be reapplied: {}",
                failures.join("; ")
            ))
        }
    }
    /// Saved links which are currently missing from the combined route.
    pub(crate) fn dropped_links(&self) -> Outcome<Vec<String>> {
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "default"])?;
        Ok(self
            .read_balance_links()?
            .into_iter()
            .filter(|link| !has_balance_route(&routes, &link.device))
            .map(|link| link.device)
            .collect())
    }
    /// One failover check. Blocks on pings, so callers keep it off the UI thread.
    pub fn failover_tick(&self, state: &mut Failover) -> Outcome<Option<String>> {
        if self.saved_mode()? != "balance" {
            *state = Failover::default();
            return Ok(None);
        }
        let links = self.read_balance_links()?;
        if links.len() != 2 {
            return Ok(None);
        }
        // The helper's sysctl does not survive a reboot.
        let policy = self.command("cat", &[HASH_POLICY]);
        if policy.ok().as_deref().map(str::trim) != Some("1") {
            let _lock = self.lock()?;
            if self.saved_mode()? != "balance" {
                return Ok(None);
            }
            self.stop_balance_locked()?;
            return Ok(Some(
                "The multipath setting was reset (for example by a reboot), so combining was stopped. Combine the links again."
                    .into(),
            ));
        }
        let rows = self.devices()?;
        if self.vpn_routed(&rows)? {
            let _lock = self.lock()?;
            if self.saved_mode()? != "balance" {
                return Ok(None);
            }
            self.stop_balance_locked()?;
            return Ok(Some(
                "A VPN took over your internet traffic, so combining was stopped.".into(),
            ));
        }
        let connected = [0, 1].map(|i| {
            rows.iter().any(|r| {
                r["device"] == links[i].device && r["state"] == "connected" && r["carrier"] != false
            })
        });
        let ping = [0, 1].map(|i| {
            connected[i]
                && self
                    .command(
                        "ping",
                        &["-n", "-c1", "-W4", "-I", &links[i].device, PING_TARGET],
                    )
                    .is_ok()
        });
        // Pings ran unlocked. The user may have stopped or recombined in the meantime.
        let Ok(_lock) = self.lock() else {
            return Ok(None);
        };
        if self.saved_mode()? != "balance" || self.read_balance_links()? != links {
            return Ok(None);
        }
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "default"])?;
        let routed = [0, 1].map(|i| has_balance_route(&routes, &links[i].device));
        let mut message = None;
        for (link, step) in links
            .iter()
            .zip(failover_steps(state, connected, ping, routed))
        {
            let dev = link.device.as_str();
            match step {
                Step::Keep => {}
                Step::Drop => {
                    // A disconnected device cannot be reapplied; NetworkManager drops its route.
                    let _ = self.nm(&["device", "reapply", dev]);
                    message = Some(format!("{dev} stopped responding and is skipped for now."));
                }
                Step::Restore => {
                    let value = |key| self.nm(&["-g", key, "device", "show", dev]);
                    if value("GENERAL.CON-UUID")? == link.uuid
                        && value("IP4.GATEWAY")?.lines().next()
                            == Some(link.gateway.to_string().as_str())
                    {
                        let route = balance_route(&link.gateway.to_string(), link.weight)?;
                        self.nm(&["device", "modify", dev, "+ipv4.routes", &route])?;
                        message = Some(format!("{dev} is back and combined again."));
                    }
                }
            }
        }
        Ok(message)
    }
    pub fn apply(&self, mode: &str) -> Outcome<String> {
        validate_mode(mode)?;
        let _lock = self.lock()?;
        self.apply_locked(mode, Vec::new())
    }
    pub(crate) fn apply_locked(
        &self,
        mode: &str,
        mut changes: Vec<StagedSetting>,
    ) -> Outcome<String> {
        validate_mode(mode)?;
        let previous_mode = self.saved_mode()?;
        if mode == "balance" {
            return self.balance(None, [1, 1]);
        }
        let backup = self.paths.state.join("original.json");
        let mut original = read_json(&backup, json!({}))?;
        let records = original
            .as_object()
            .ok_or("Invalid route backup; restore data was preserved")?;
        for value in records.values() {
            saved_metrics(value)?;
        }
        let uuids = self.nm(&["-g", "UUID", "connection", "show"])?;
        let mut plan = Vec::new();
        for uuid in uuids.lines().filter(|uuid| !uuid.is_empty()) {
            if mode == "restore" && original.get(uuid).is_none() {
                continue;
            }
            let get = |key| self.nm(&["-g", key, "connection", "show", "uuid", uuid]);
            let kind = get("connection.type")?;
            let kind = match kind.as_str() {
                "802-11-wireless" => "wifi",
                "802-3-ethernet" => "ethernet",
                _ => continue,
            };
            let metrics = json!([get("ipv4.route-metric")?, get("ipv6.route-metric")?]);
            let before = saved_metrics(&metrics)?;
            if original.get(uuid).is_none() {
                original[uuid] = metrics;
            }
            let metric = if mode == kind { "100" } else { "2000" };
            let values = if mode == "restore" {
                saved_metrics(&original[uuid])?
            } else {
                [metric.into(), metric.into()]
            };
            plan.push((uuid, before, values));
        }
        let preference = self.paths.state.join("preference.json");
        let saved = if mode == "restore" { "system" } else { mode };
        changes.insert(
            0,
            StagedSetting::new(preference, Some(&json!({"mode":saved})))?,
        );
        if mode == "restore" && backup.exists() {
            changes.push(StagedSetting::new(backup.clone(), None)?);
        }
        let mut active = self.devices()?;
        let previous_balance = if previous_mode == "balance" {
            let links = self.read_balance_links()?;
            self.links_active(&links, &active)?.then_some(links)
        } else {
            None
        };
        if !plan.is_empty() && mode != "restore" {
            write_json(&backup, &original)?;
        }
        let modify = |uuid: &str, values: &[String; 2]| {
            self.nm(&[
                "connection",
                "modify",
                "uuid",
                uuid,
                "ipv4.route-metric",
                &values[0],
                "ipv6.route-metric",
                &values[1],
            ])
        };
        let mut attempted = 0;
        let change = (|| {
            for (id, _, values) in &plan {
                // A timed-out modify can have reached NetworkManager.
                attempted += 1;
                modify(id, values)?;
            }
            let current = self.devices()?;
            for row in &current {
                if !active.iter().any(|old| old["device"] == row["device"]) {
                    active.push(row.clone());
                }
            }
            let errors = self.reapply(&current);
            if !errors.is_empty() {
                return Err(format!(
                    "Active links need attention: {}",
                    errors.join("; ")
                ));
            }
            StagedSetting::commit(&mut changes)
        })();
        if let Err(cause) = change {
            let mut failures = Vec::new();
            for (id, before, _) in plan[..attempted].iter().rev() {
                if let Err(e) = modify(id, before) {
                    failures.push(format!("{id}: {e}"));
                }
            }
            failures.extend(self.reapply(&active));
            if let Some(links) = previous_balance.as_ref() {
                let restore = (|| {
                    if !self.links_active(links, &self.devices()?)? {
                        self.balance(Some(links), [1, 1])?;
                    }
                    if !self.links_active(links, &self.devices()?)? {
                        return Err(
                            "The original multipath default could not be verified.".to_owned()
                        );
                    }
                    Ok(())
                })();
                if let Err(e) = restore {
                    failures.push(format!("Previous runtime balance was not recovered: {e}"));
                }
            }
            let recovery = if failures.is_empty() {
                "Previous metrics and active settings reapplied.".to_string()
            } else {
                let prior = plan[..attempted]
                    .iter()
                    .map(|(id, metrics, _)| ((*id).to_owned(), json!(metrics)))
                    .collect::<serde_json::Map<_, _>>();
                let previous = json!({"metrics":prior,"balance_links":previous_balance,"active_devices":active.iter().filter(|r|physical(field(r,"type"))).map(|r|field(r,"device")).collect::<Vec<_>>()});
                let recovery = self.paths.state.join(format!(
                    "metric-recovery-{}-{}.json",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                let location = match write_json(&recovery, &previous) {
                    Ok(()) => format!("Previous settings recorded at {}.", recovery.display()),
                    Err(e) => {
                        format!("Could not save recovery data: {e}. Previous settings: {previous}.")
                    }
                };
                format!(
                    "Recovery needs attention: {}. {location}",
                    failures.join("; ")
                )
            };
            return Err(format!("{cause}. {recovery}"));
        }
        Ok(if mode == "restore" {
            "Original priorities restored."
        } else {
            "Preference saved and applied. VPN profiles were left unchanged."
        }
        .into())
    }
}
fn validate_mode(mode: &str) -> Outcome<()> {
    if matches!(mode, "wifi" | "ethernet" | "restore" | "balance") {
        Ok(())
    } else {
        Err("Unknown internet preference".into())
    }
}
