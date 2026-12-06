use super::*;
use crate::network::{field, is_tunnel, physical, tunnel};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct BalanceLink {
    device: String,
    uuid: String,
    gateway: Ipv4Addr,
}

pub(crate) fn speedify() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("speedify_cli"))
        .chain([PathBuf::from("/usr/share/speedify/speedify_cli")])
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}
pub(crate) fn balance_candidates(rows: &[Value]) -> Outcome<Vec<Value>> {
    if rows
        .iter()
        .any(|r| is_tunnel(r) && field(r, "state").starts_with("connected"))
    {
        return Err("A VPN or tunnel is connected. Keep your current VPN and choose Wi-Fi or Ethernet, or configure a bonding VPN separately.".into());
    }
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
pub(crate) fn balance_route(raw: &str) -> Outcome<String> {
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
    Ok(format!("0.0.0.0/0 {gateway} 50 weight=1"))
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
        let selected = balance_candidates(&self.devices()?)?;
        // A live kernel tunnel can be managed outside NetworkManager.
        let links = self.ip_rows(&["-j", "-d", "link", "show"])?;
        if links.iter().any(|link| {
            tunnel(field(&link["linkinfo"], "info_kind"))
                && link["flags"]
                    .as_array()
                    .is_some_and(|f| f.iter().any(|v| v == "UP"))
        }) {
            return Err("A VPN or tunnel is active. Combining interfaces was cancelled.".into());
        }
        Ok(selected)
    }
    fn balance_active(&self, expected: &[BalanceLink]) -> Outcome<bool> {
        if expected.len() != 2 || expected[0].device == expected[1].device {
            return Ok(false);
        }
        let routes = self.ip_rows(&["-j", "-4", "route", "show", "default"])?;
        Ok(routes.iter().any(|route| {
            let Some(hops) = route["nexthops"].as_array() else {
                return false;
            };
            route["metric"] == 50
                && hops.len() == expected.len()
                && expected.iter().all(|link| {
                    hops.iter().any(|hop| {
                        hop["dev"] == link.device
                            && hop["gateway"] == link.gateway.to_string()
                            && hop.get("weight").is_none_or(|weight| weight == 1)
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
        if !self.balance_active(links)? {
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
    fn balance(&self, restore: Option<&[BalanceLink]>) -> Outcome<String> {
        let rows = self.checked_links()?;
        let mut plan = Vec::new();
        for row in &rows {
            let dev = field(row, "device");
            let connectivity =
                self.nm(&["-g", "GENERAL.IP4-CONNECTIVITY", "device", "show", dev])?;
            if connectivity.split_ascii_whitespace().next() != Some("4") {
                return Err(format!(
                    "{dev} does not have confirmed IPv4 Internet connectivity. Local balancing was not applied."
                ));
            }
            let gw = self.nm(&["-g", "IP4.GATEWAY", "device", "show", dev])?;
            let route = balance_route(gw.lines().next().unwrap_or(""))?;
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
                },
                route,
            ));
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
                self.nm(&["device", "modify", dev, "+ipv4.routes", route])?;
            }
            if !self.balance_active(&expected)? {
                return Err("NetworkManager did not produce the combined IPv4 route.".into());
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
        Ok("IPv4 load balancing is active for this session. Reconnects or restarts restore saved priorities. IPv6 is unchanged.".into())
    }
    fn bond(&self) -> Outcome<String> {
        self.checked_links()?;
        let cli = speedify().ok_or(
            "Install and sign in to Speedify first. Combined speed requires a bonding service.",
        )?;
        let cli = cli.to_str().ok_or("Invalid Speedify executable path")?;
        self.command(cli, &["mode", "speed"])?;
        self.command(cli, &["connect"])?;
        let state: Value = serde_json::from_str(&self.command(cli, &["state"])?).map_err(err)?;
        if state["state"] != "CONNECTED" {
            return Err("Speedify has not confirmed a connected bonding session. Check the provider application.".into());
        }
        Ok("Speedify reports connected in Speed mode. Check its adapter status to confirm both links participate.".into())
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
        match mode {
            "balance" => return self.balance(None),
            "bond" => return self.bond(),
            _ => {}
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
                        self.balance(Some(links))?;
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
    if matches!(mode, "wifi" | "ethernet" | "restore" | "balance" | "bond") {
        Ok(())
    } else {
        Err("Unknown internet preference".into())
    }
}
