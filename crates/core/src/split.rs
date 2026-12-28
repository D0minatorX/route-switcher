//! Split tunnelling: per-app VPN/bypass choices plus optional destination routes.
use super::*;
use ipnet::Ipv4Net;
use std::net::Ipv4Addr;

pub(crate) const TABLE: &str = "5253";
pub(crate) const PRIORITY: &str = "5253";
const MAX_CIDRS: usize = 64;
const MAX_APPS: usize = 256;
const HELPER: &str = "/usr/local/libexec/route-switcher-netns";
const PKEXEC: &str = "/usr/bin/pkexec";

fn config_path(s: &Service) -> PathBuf {
    s.paths.config.join("split.json")
}
fn applied_path(s: &Service) -> PathBuf {
    s.paths.state.join("split-applied.json")
}
fn default_config() -> Value {
    json!({"version":1,"mode":"off","apps":{},"cidrs":[]})
}

/// Validates one destination and returns its canonical form.
pub(crate) fn parse_cidr(raw: &str) -> Outcome<Ipv4Net> {
    let raw = raw.trim();
    let net = raw
        .parse::<Ipv4Net>()
        .or_else(|_| raw.parse::<Ipv4Addr>().map(Ipv4Net::from))
        .map_err(|_| {
            format!("'{raw}' is not an IPv4 address or CIDR range (IPv6 is not supported).")
        })?
        .trunc();
    let ip = net.addr();
    if net.prefix_len() == 0 {
        return Err("Refusing 0.0.0.0/0: use the VPN itself for all traffic.".into());
    }
    if ip.is_loopback() || ip.is_multicast() || ip.is_unspecified() || ip.is_broadcast() {
        return Err(format!("'{raw}' is not a routable destination."));
    }
    Ok(net)
}

/// Commands (without the leading `ip`) that realise a destination split.
pub(crate) fn plan(
    mode: &str,
    cidrs: &[Ipv4Net],
    dev: &str,
    via: Option<Ipv4Addr>,
) -> Outcome<Vec<Vec<String>>> {
    let v = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let mut out = Vec::new();
    match mode {
        "exclude" => {
            let via = via.ok_or("No physical gateway is available for bypass routes.")?;
            out.push(v(&[
                "-4",
                "route",
                "replace",
                "default",
                "via",
                &via.to_string(),
                "dev",
                dev,
                "onlink",
                "table",
                TABLE,
            ]));
            for c in cidrs {
                out.push(v(&[
                    "-4",
                    "rule",
                    "add",
                    "to",
                    &c.to_string(),
                    "lookup",
                    TABLE,
                    "priority",
                    PRIORITY,
                ]));
            }
        }
        "include" => {
            for c in cidrs {
                out.push(v(&[
                    "-4",
                    "route",
                    "replace",
                    &c.to_string(),
                    "dev",
                    dev,
                    "proto",
                    "253",
                ]));
            }
        }
        _ => return Err("Unknown split mode.".into()),
    }
    Ok(out)
}

fn pick_default(routes: &[Value], allowed: &[String]) -> Option<(String, Option<Ipv4Addr>)> {
    routes
        .iter()
        .filter(|r| r["dst"] == "default")
        .filter(|r| {
            r["dev"]
                .as_str()
                .is_some_and(|d| allowed.iter().any(|a| a == d))
        })
        .min_by_key(|r| r["metric"].as_u64().unwrap_or(0))
        .and_then(|r| {
            Some((
                r["dev"].as_str()?.to_owned(),
                r["gateway"].as_str().and_then(|g| g.parse().ok()),
            ))
        })
}

impl Service {
    pub fn split_config(&self) -> Outcome<Value> {
        let raw = read_json(&config_path(self), default_config())?;
        let mode = raw["mode"].as_str().unwrap_or("");
        if raw["version"] != 1
            || !matches!(mode, "off" | "include" | "exclude")
            || !raw["apps"].is_object()
            || !raw["cidrs"].is_array()
        {
            return Err("Invalid split tunnel file.".into());
        }
        Ok(raw)
    }
    pub fn save_split(&self, mode: &str, apps: &[String], cidrs: &[String]) -> Outcome<Value> {
        if !matches!(mode, "off" | "include" | "exclude") {
            return Err(
                "Choose Off, Only selected via VPN, or Everything via VPN except selected.".into(),
            );
        }
        if apps.len() > MAX_APPS || cidrs.len() > MAX_CIDRS {
            return Err("Too many split tunnel entries.".into());
        }
        let mut app_map = serde_json::Map::new();
        for id in apps {
            crate::apps::route_id(id)?;
            app_map.insert(id.clone(), true.into());
        }
        let mut nets = Vec::new();
        for c in cidrs {
            let n = parse_cidr(c)?.to_string();
            if !nets.contains(&n) {
                nets.push(n);
            }
        }
        let config = json!({"version":1,"mode":mode,"apps":app_map,"cidrs":nets});
        let _lock = self.lock()?;
        write_json(&config_path(self), &config)?;
        Ok(config)
    }
    /// Route an app should use: an explicit assignment wins, then the split mode decides.
    pub fn app_route(&self, id: &str) -> Option<String> {
        if let Some(r) = self.app_rules().get(id).and_then(Value::as_str) {
            return Some(r.to_owned());
        }
        let config = self.split_config().ok()?;
        let listed = config["apps"].get(id).is_some();
        match (config["mode"].as_str()?, listed) {
            ("include", true) => Some("vpn".into()),
            ("include", false) => Some("direct".into()),
            ("exclude", true) => Some("direct".into()),
            _ => None,
        }
    }
    /// Picks the single connected physical device used for vpn/direct app launches.
    pub(crate) fn egress_device(&self) -> Outcome<String> {
        let candidates = self
            .devices()?
            .iter()
            .filter(|r| {
                network::physical(network::field(r, "type"))
                    && r["state"] == "connected"
                    && r["carrier"] != false
            })
            .map(|r| network::field(r, "device").to_owned())
            .collect::<Vec<_>>();
        match candidates.as_slice() {
            [] => Err("No connected Wi-Fi or Ethernet interface.".into()),
            [one] => Ok(one.clone()),
            _ => {
                let routes = self.ip_rows(&["-j", "-4", "route", "show", "table", "main"])?;
                pick_default(&routes, &candidates)
                    .map(|(d, _)| d)
                    .ok_or_else(|| "Could not choose a physical interface.".into())
            }
        }
    }
    pub fn split_status(&self) -> Value {
        let config = self.split_config();
        let applied = read_json(&applied_path(self), Value::Null).unwrap_or(Value::Null);
        json!({"config":config.as_ref().ok().cloned().unwrap_or_else(default_config),
            "error":config.err(),"applied":applied})
    }
    pub fn split_clear(&self) -> Outcome<String> {
        let _lock = self.lock()?;
        self.command(PKEXEC, &[HELPER, "--split", "clear"])?;
        let _ = fs::remove_file(applied_path(self));
        Ok("Split tunnel routes removed.".into())
    }
    pub fn split_apply(&self) -> Outcome<String> {
        let config = self.split_config()?;
        let mode = config["mode"].as_str().unwrap_or("off").to_owned();
        let cidrs = config["cidrs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(parse_cidr)
            .collect::<Outcome<Vec<_>>>()?;
        if mode == "off" || cidrs.is_empty() {
            return self.split_clear();
        }
        let rows = self.devices()?;
        let (dev, via) = if mode == "exclude" {
            let physical = rows
                .iter()
                .filter(|r| {
                    network::physical(network::field(r, "type")) && r["state"] == "connected"
                })
                .map(|r| network::field(r, "device").to_owned())
                .collect::<Vec<_>>();
            let routes = self.ip_rows(&["-j", "-4", "route", "show", "table", "main"])?;
            let (d, g) = pick_default(&routes, &physical)
                .ok_or("No physical default route found for bypass.")?;
            (
                d,
                Some(g.ok_or("The physical default route has no gateway.")?),
            )
        } else {
            let tun = rows
                .iter()
                .find(|r| {
                    network::is_tunnel(r) && network::field(r, "state").starts_with("connected")
                })
                .ok_or("Connect a VPN before applying 'Only selected via VPN'.")?;
            (network::field(tun, "device").to_owned(), None)
        };
        plan(&mode, &cidrs, &dev, via)?;
        let list = cidrs
            .iter()
            .map(Ipv4Net::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let via_s = via.map(|v| v.to_string());
        let mut argv = vec![HELPER, "--split", "apply", "--mode", &mode, "--dev", &dev];
        if let Some(v) = &via_s {
            argv.extend(["--via", v]);
        }
        argv.extend(["--cidrs", &list]);
        let _lock = self.lock()?;
        self.command(PKEXEC, &argv)?;
        write_json(
            &applied_path(self),
            &json!({"mode":mode,"dev":dev,"via":via_s,"cidrs":list.split(',').collect::<Vec<_>>()}),
        )?;
        Ok(format!(
            "Split tunnel applied for {} destination(s).",
            cidrs.len()
        ))
    }
    /// Machine-readable state for scripts and the Decky plugin.
    pub fn cli_status(&self) -> Value {
        json!({"version":env!("CARGO_PKG_VERSION"),
            "snapshot":self.snapshot().unwrap_or(Value::Null),
            "apps":self.app_rules(),"split":self.split_status(),"helper":self.helper_status(),
            "preference":self.saved_mode().ok()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn service(dir: &Path, log: Arc<Mutex<Vec<String>>>) -> Service {
        let mut s = Service::with_home(dir.to_owned());
        s.runner = Arc::new(move |cmd: &str, args: &[&str]| {
            log.lock()
                .unwrap()
                .push(format!("{cmd} {}", args.join(" ")));
            Ok(match (cmd, args) {
                ("nmcli", [.., "device", "status"]) => {
                    "wlan0:wifi:connected:Home\nwg0:wireguard:connected:VPN".into()
                }
                ("ip", ["-j", "-4", "route", "show", "table", "main"]) => {
                    r#"[{"dst":"default","gateway":"192.168.1.1","dev":"wlan0","metric":600}]"#
                        .into()
                }
                _ => String::new(),
            })
        });
        s
    }

    #[test]
    fn validates_destinations() {
        assert_eq!(
            parse_cidr("203.0.113.9/24").unwrap().to_string(),
            "203.0.113.0/24"
        );
        assert_eq!(
            parse_cidr("198.51.100.4").unwrap().to_string(),
            "198.51.100.4/32"
        );
        for bad in [
            "0.0.0.0/0",
            "127.0.0.1",
            "::1",
            "x",
            "224.0.0.1",
            "1.2.3.4; rm",
        ] {
            assert!(parse_cidr(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plans_exact_ip_commands() {
        let nets = [parse_cidr("203.0.113.0/24").unwrap()];
        let ex = plan(
            "exclude",
            &nets,
            "wlan0",
            Some("192.168.1.1".parse().unwrap()),
        )
        .unwrap();
        assert_eq!(
            ex[0].join(" "),
            "-4 route replace default via 192.168.1.1 dev wlan0 onlink table 5253"
        );
        assert_eq!(
            ex[1].join(" "),
            "-4 rule add to 203.0.113.0/24 lookup 5253 priority 5253"
        );
        let inc = plan("include", &nets, "wg0", None).unwrap();
        assert_eq!(
            inc[0].join(" "),
            "-4 route replace 203.0.113.0/24 dev wg0 proto 253"
        );
        assert!(plan("exclude", &nets, "wlan0", None).is_err());
        assert!(plan("bogus", &nets, "wlan0", None).is_err());
    }

    #[test]
    fn saves_config_and_derives_app_routes() {
        let dir = tempfile::tempdir().unwrap();
        let s = service(dir.path(), Arc::default());
        assert_eq!(s.split_config().unwrap()["mode"], "off");
        assert!(s.app_route("a").is_none());
        s.save_split("include", &["a".into()], &["10.1.0.0/16".into()])
            .unwrap();
        assert_eq!(s.app_route("a").as_deref(), Some("vpn"));
        assert_eq!(s.app_route("b").as_deref(), Some("direct"));
        s.save_split("exclude", &["a".into()], &[]).unwrap();
        assert_eq!(s.app_route("a").as_deref(), Some("direct"));
        assert!(s.app_route("b").is_none());
        assert!(s.save_split("bad", &[], &[]).is_err());
        assert!(s.save_split("off", &[], &["0.0.0.0/0".into()]).is_err());
    }

    #[test]
    fn apply_invokes_helper_with_validated_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let s = service(dir.path(), log.clone());
        s.save_split("exclude", &[], &["203.0.113.0/24".into()])
            .unwrap();
        s.split_apply().unwrap();
        let last = log.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            last,
            format!(
                "{PKEXEC} {HELPER} --split apply --mode exclude --dev wlan0 --via 192.168.1.1 --cidrs 203.0.113.0/24"
            )
        );
        assert_eq!(s.split_status()["applied"]["dev"], "wlan0");
        s.save_split("off", &[], &[]).unwrap();
        s.split_apply().unwrap();
        assert!(
            log.lock()
                .unwrap()
                .last()
                .unwrap()
                .ends_with("--split clear")
        );
        assert!(s.split_status()["applied"].is_null());
    }
}
