use super::*;
use std::net::SocketAddr;

pub(crate) fn parse_devices(raw: &str) -> Outcome<Vec<Value>> {
    raw.lines().filter(|l|!l.is_empty()).map(|line|{
        let mut fields=Vec::new();let mut field=String::new();let mut escape=false;
        for c in line.chars(){match c {
            _ if escape=>{field.push(c);escape=false;},'\\'=>escape=true,':'=>fields.push(std::mem::take(&mut field)),_=>field.push(c)
        }}
        fields.push(field);
        if escape || fields.len()!=4 || fields[..3].iter().any(String::is_empty)
            || fields[0].contains('/') || fields[0].starts_with('-') || fields[0].chars().any(char::is_control) {
            return Err("Malformed NetworkManager device fields".into());
        }
        let mut row=json!({"device":fields[0],"type":fields[1],"state":fields[2],"connection":fields[3]});
        if fields[1]=="ethernet"{
            row["carrier"]=json!(fs::read_to_string(Path::new("/sys/class/net").join(&fields[0]).join("carrier")).ok().and_then(|s|match s.trim(){"0"=>Some(false),"1"=>Some(true),_=>None}));
        }
        Ok(row)
    }).collect()
}
pub(crate) fn physical(kind: &str) -> bool {
    matches!(kind, "ethernet" | "wifi")
}
pub(crate) fn tunnel(kind: &str) -> bool {
    matches!(
        kind,
        "vpn"
            | "wireguard"
            | "tun"
            | "ip-tunnel"
            | "ipip"
            | "gre"
            | "sit"
            | "vti"
            | "xfrm"
            | "ovpn"
    )
}
pub(crate) fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}
pub(crate) fn is_tunnel(row: &Value) -> bool {
    tunnel(field(row, "type")) || tunnel(field(row, "link_kind"))
}
fn find<'a>(rows: &'a [Value], key: &str, target: &str) -> Option<&'a Value> {
    rows.iter().find(|r| field(r, key) == target)
}
fn endpoint(peers: &str) -> Option<SocketAddr> {
    let mut endpoints = peers.split("endpoint").skip(1).filter_map(|s| {
        let s = s.trim_start().strip_prefix(['=', ':'])?.trim_start();
        s.split([',', ';', ' ', '\t', '\n']).next()
    });
    let remote = endpoints.next()?.parse::<SocketAddr>().ok()?;
    (endpoints.next().is_none() && remote.port() != 0).then_some(remote)
}
fn prefix(text: &str) -> Option<ipnet::Ipv4Net> {
    match text {
        "default" | "all" => Some(ipnet::Ipv4Net::default()),
        s => s.parse().ok().or_else(|| {
            s.parse::<std::net::Ipv4Addr>()
                .ok()
                .map(ipnet::Ipv4Net::from)
        }),
    }
}
fn bounds(net: ipnet::Ipv4Net) -> (u64, u64) {
    (
        u64::from(u32::from(net.network())),
        u64::from(u32::from(net.broadcast())) + 1,
    )
}
fn supported_rule(rule: &Value) -> bool {
    let Some(fields) = rule.as_object() else {
        return false;
    };
    fields.keys().all(|key| {
        matches!(
            key.as_str(),
            "src"
                | "from"
                | "dst"
                | "to"
                | "table"
                | "priority"
                | "protocol"
                | "fwmark"
                | "fwmask"
                | "not"
                | "suppress_prefixlength"
                | "suppress_prefixlen"
                | "action"
                | "flags"
        )
    }) && ["src", "from"]
        .iter()
        .all(|k| rule.get(*k).is_none_or(|v| v == "all" || v == "0.0.0.0/0"))
        && rule.get("flags").is_none_or(|v| {
            v.as_array()
                .is_some_and(|flags| flags.iter().all(|f| f == "not"))
        })
}

// Host-originated traffic matches loopback ingress. Forwarded lookups use the
// actual veth and source. Only specialize a positive, unambiguous interface selector.
pub(crate) fn context_rules(rules: Vec<Value>, ingress: Option<&str>) -> Outcome<Vec<Value>> {
    let mut scoped = Vec::new();
    for mut rule in rules {
        let obj = rule.as_object_mut().ok_or("Malformed policy rule")?;
        let iif = obj.remove("iif").or_else(|| obj.remove("iifname"));
        if let Some(iif) = iif {
            let name = iif
                .as_str()
                .filter(|n| !n.is_empty())
                .ok_or("Invalid ingress interface")?;
            if obj.contains_key("not")
                || obj
                    .get("flags")
                    .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
                || !supported_rule(&rule)
            {
                return Err("Unsupported ingress policy".into());
            }
            if name != ingress.unwrap_or("lo") {
                continue;
            }
        }
        scoped.push(rule);
    }
    Ok(scoped)
}
/// Verify host-originated, unmarked public IPv4 egress with an iproute2 JSON reader.
/// A transport peer may be excluded only after separate verification. Mixed,
/// unsupported or changing policy leaves the egress unverified.
pub fn verify_ipv4_egress(
    device: &str,
    transport: Option<std::net::Ipv4Addr>,
    ip: impl FnMut(&[&str]) -> Outcome<Vec<Value>>,
) -> Outcome<bool> {
    verify_ipv4_flow(device, transport, None, ip)
}

pub(crate) fn verify_ipv4_flow(
    device: &str,
    transport: Option<std::net::Ipv4Addr>,
    forward: Option<(&str, std::net::Ipv4Addr)>,
    mut ip: impl FnMut(&[&str]) -> Outcome<Vec<Value>>,
) -> Outcome<bool> {
    use std::{collections::BTreeSet, net::Ipv4Addr};
    const RULES: &[&str] = &["-j", "-4", "rule", "show"];
    const ROUTES: &[&str] = &["-j", "-4", "route", "show", "table", "all"];
    const MAX_REGIONS: usize = 96;
    let deadline = Instant::now() + Duration::from_secs(3);
    let rules = ip(RULES)?;
    let routes = ip(ROUTES)?;
    if device.is_empty()
        || rules.is_empty()
        || routes.is_empty()
        || rules.len() > 256
        || routes.len() > 2048
    {
        return Ok(false);
    }
    let mut breaks = BTreeSet::from([0, 1u64 << 32]);
    let mut exempt = Vec::new();
    for net in [
        "0.0.0.0/8",
        "10.0.0.0/8",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "169.254.0.0/16",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "224.0.0.0/4",
        "240.0.0.0/4",
    ]
    .into_iter()
    .map(|n| prefix(n).unwrap())
    .chain(transport.map(ipnet::Ipv4Net::from))
    {
        let (lo, hi) = bounds(net);
        breaks.extend([lo, hi]);
        exempt.push((lo, hi));
    }
    let Ok(scoped) = context_rules(rules.clone(), forward.map(|(iif, _)| iif)) else {
        return Ok(false);
    };
    for rule in &scoped {
        if !supported_rule(rule) {
            return Ok(false);
        }
        if let Some(dst) = rule.get("dst").or_else(|| rule.get("to")) {
            let Some(net) = dst.as_str().and_then(prefix) else {
                return Ok(false);
            };
            let (lo, hi) = bounds(net);
            breaks.extend([lo, hi]);
        }
    }
    for route in &routes {
        let Some(net) = route["dst"].as_str().and_then(prefix) else {
            return Ok(false);
        };
        // TOS/source-dependent lookup can differ within one destination region.
        if route.get("tos").is_some_and(|v| v != 0 && v != "0x00")
            || route
                .get("from")
                .is_some_and(|v| v != "all" && v != "0.0.0.0/0")
        {
            return Ok(false);
        }
        let (lo, hi) = bounds(net);
        breaks.extend([lo, hi]);
    }
    let edges: Vec<_> = breaks.into_iter().collect();
    let regions: Vec<_> = edges
        .windows(2)
        .filter(|r| !exempt.iter().any(|&(lo, hi)| lo <= r[0] && r[1] <= hi))
        .collect();
    if regions.is_empty() || regions.len() > MAX_REGIONS {
        return Ok(false);
    }
    for region in regions {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let (lo, hi) = (region[0], region[1]);
        let addr = Ipv4Addr::from((lo + (hi - lo - 1) / 2) as u32);
        let destination = addr.to_string();
        let mut lookup = vec!["-j", "-4", "route", "get", "fibmatch", &destination];
        let source;
        if let Some((iif, ip)) = forward {
            source = ip.to_string();
            lookup.extend(["from", &source, "iif", iif]);
        }
        let matches = ip(&lookup)?;
        let [route] = matches.as_slice() else {
            return Ok(false);
        };
        let Some((start, end)) = route["dst"].as_str().and_then(prefix).map(bounds) else {
            return Ok(false);
        };
        if ["nexthops", "nhid", "encap"]
            .iter()
            .any(|k| route.get(*k).is_some())
        {
            return Ok(false);
        }
        // Only the effective FIB entry can establish that a public /32 is delivered
        // locally. A local-table entry can coexist with a selected unicast route.
        if hi - lo == 1
            && start == lo
            && end == hi
            && ((route["type"] == "local" && route["scope"] == "host")
                || (route["type"] == "broadcast"
                    && route["scope"] == "link"
                    && (route["table"] == "local"
                        || route["table"] == 255
                        || route["table"] == "255")))
        {
            continue;
        }
        if route["dev"] != device
            || start > lo
            || end < hi
            || route.get("type").is_some_and(|t| t != "unicast")
        {
            return Ok(false);
        }
    }
    // A changed FIB invalidates the region boundaries used for earlier lookups.
    Ok(Instant::now() < deadline
        && ip(RULES)? == rules
        && ip(ROUTES)? == routes
        && Instant::now() < deadline)
}
fn checked_at() -> String {
    // ISO 8601 UTC without depending on hostname- or locale-specific date output.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut dt = std::mem::MaybeUninit::uninit();
        if libc::gmtime_r(&now, dt.as_mut_ptr()).is_null() {
            return String::new();
        }
        let dt = dt.assume_init();
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            dt.tm_year + 1900,
            dt.tm_mon + 1,
            dt.tm_mday,
            dt.tm_hour,
            dt.tm_min,
            dt.tm_sec
        )
    }
}
impl Service {
    pub(crate) fn devices(&self) -> Outcome<Vec<Value>> {
        parse_devices(&self.nm(&[
            "-t",
            "-f",
            "DEVICE,TYPE,STATE,CONNECTION",
            "device",
            "status",
        ])?)
    }
    pub(crate) fn ip_rows(&self, args: &[&str]) -> Outcome<Vec<Value>> {
        serde_json::from_str(&self.command("ip", args)?).map_err(err)
    }
    fn underlay(&self, device: &str, rows: &[Value]) -> Option<(String, std::net::IpAddr)> {
        let id = self
            .nm(&["-g", "GENERAL.CON-UUID", "device", "show", device])
            .ok()?;
        let peers = self
            .nm(&[
                "--escape",
                "no",
                "-g",
                "wireguard.peers",
                "connection",
                "show",
                &id,
            ])
            .ok()?;
        let remote = endpoint(&peers)?.ip();
        let mark = self
            .nm(&["-g", "wireguard.fwmark", "connection", "show", &id])
            .ok()?;
        let mark = if let Some(hex) = mark.trim().strip_prefix("0x") {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            mark.trim().parse::<u32>().ok()?
        };
        let result = self
            .ip_rows(&[
                "-j",
                if remote.is_ipv4() { "-4" } else { "-6" },
                "route",
                "get",
                &remote.to_string(),
                "mark",
                &mark.to_string(),
            ])
            .ok()?;
        let output = result.first()?["dev"].as_str()?;
        physical(field(find(rows, "device", output)?, "type")).then(|| (output.to_owned(), remote))
    }
    pub fn snapshot(&self) -> Outcome<Value> {
        let mut rows = self.devices()?;
        let mut warnings = Vec::new();
        let mut observe = |args: &[&str]| {
            self.ip_rows(args).unwrap_or_else(|_| {
                warnings.push(format!("ip {}", args.join(" ")));
                Vec::new()
            })
        };
        let addrs = observe(&["-j", "address", "show"]);
        let links = observe(&["-j", "-d", "link", "show"]);
        let route = observe(&["-j", "-4", "route", "get", "1.1.1.1"]);
        for row in &mut rows {
            let dev = field(row, "device").to_owned();
            let link = find(&links, "ifname", &dev).unwrap_or(&Value::Null);
            row["link_kind"] = link["linkinfo"]["info_kind"].clone();
            if row["type"] == "ethernet"
                && let Some(flags) = link["flags"].as_array()
            {
                if flags.iter().any(|f| f == "LOWER_UP") {
                    row["carrier"] = true.into();
                } else if flags.iter().any(|f| f == "NO-CARRIER") {
                    row["carrier"] = false.into();
                }
            }
            let addresses = find(&addrs, "ifname", &dev)
                .and_then(|v| v["addr_info"].as_array())
                .into_iter()
                .flatten()
                .filter(|a| a["family"] == "inet" && a["scope"] != "host")
                .filter_map(|a| {
                    Some(format!(
                        "{}/{}",
                        a["local"].as_str()?.parse::<std::net::Ipv4Addr>().ok()?,
                        a["prefixlen"].as_u64().filter(|n| *n <= 32)?
                    ))
                })
                .collect::<Vec<_>>();
            row["addresses"] = json!(addresses);
            if physical(field(row, "type")) {
                let connectivity = self
                    .nm(&["-g", "GENERAL.IP4-CONNECTIVITY", "device", "show", &dev])
                    .unwrap_or_default();
                row["connectivity"] = match connectivity.split_whitespace().next() {
                    Some("1") => "none",
                    Some("2") => "portal",
                    Some("3") => "limited",
                    Some("4") => "full",
                    _ => "unknown",
                }
                .into();
            }
        }
        let device = route.first().and_then(|r| r["dev"].as_str());
        let dev = device.unwrap_or("");
        let row = find(&rows, "device", dev).unwrap_or(&Value::Null);
        let kernel_kind = find(&links, "ifname", dev)
            .map(|row| field(&row["linkinfo"], "info_kind"))
            .unwrap_or("");
        let candidate_tunnel = is_tunnel(row) || tunnel(kernel_kind);
        let peer = if candidate_tunnel && [field(row, "type"), kernel_kind].contains(&"wireguard") {
            self.underlay(dev, &rows)
        } else {
            None
        };
        let transport = peer.as_ref().and_then(|(_, ip)| {
            if let std::net::IpAddr::V4(addr) = ip {
                Some(*addr)
            } else {
                None
            }
        });
        let mix = self.saved_mode()? == "balance";
        let dropped = if mix {
            self.dropped_links().unwrap_or_default()
        } else {
            Vec::new()
        };
        let combined = mix && self.saved_balance_active(&rows)?;
        // A combined route has two paths, which the single-egress proof cannot describe.
        let device = if combined { None } else { device };
        let unverified = device.is_some()
            && (route.len() != 1
                || !(candidate_tunnel || physical(field(row, "type")))
                || !verify_ipv4_egress(dev, transport, |args| self.ip_rows(args)).unwrap_or(false));
        let vpn = candidate_tunnel && !unverified;
        let device = if unverified { None } else { device };
        if unverified {
            warnings.push("General IPv4 internet route unverified".into());
        }
        let source = if physical(field(row, "type")) && !vpn {
            device.map(str::to_owned)
        } else if vpn {
            peer.map(|(dev, _)| dev)
        } else {
            None
        };
        let text = match source.as_deref() {
            None if combined => "Internet: Wi-Fi + Ethernet combined".into(),
            Some(src) => {
                let kind = if find(&rows, "device", src).is_some_and(|r| r["type"] == "wifi") {
                    "Wi-Fi"
                } else {
                    "Ethernet"
                };
                format!(
                    "Internet source: {kind} ({src}){} → Internet",
                    if vpn {
                        format!(" → VPN ({dev})")
                    } else {
                        String::new()
                    }
                )
            }
            None if unverified => "General IPv4 internet route unverified".into(),
            None if vpn => format!("Internet route: VPN via {dev} · physical source unverified"),
            None if device.is_some() => format!("Internet route: direct via {dev}"),
            None => "No IPv4 internet route found".into(),
        };
        let tunnels = rows
            .iter()
            .filter(|r| is_tunnel(r) && field(r, "state").starts_with("connected"))
            .collect::<Vec<_>>();
        let mut mode = self.saved_mode()?;
        if mode == "balance" && !combined {
            mode = "system".into();
        }
        let internet = self
            .nm(&["networking", "connectivity"])
            .unwrap_or_else(|_| "unknown".into());
        let details = self.nm(&["-f", "DEVICE,TYPE,STATE,CONNECTION", "device", "status"])?;
        Ok(
            json!({"devices":rows,"tunnels":tunnels,"mode":mode,"mix":mix,"dropped":dropped,"details":details,
            "effective":{"device":device,"vpn":device.map(|_| vpn),"physical_device":source,"text":text},"internet":internet,"checked_at":checked_at(),"observation_warnings":warnings}),
        )
    }
    pub fn diagnostics(&self, data: &Value) -> String {
        let devices=data["devices"].as_array().into_iter().flatten().map(|r|json!({
            "type":r["type"],"state":r["state"],"carrier":r["carrier"],"connectivity":r["connectivity"]
        })).collect::<Vec<_>>();
        let count = self.sessions().as_array().map(Vec::len).unwrap_or_default();
        let helper = self.helper_status();
        serde_json::to_string_pretty(&json!({"app":"Route Switcher","format":1,"checked_at":data["checked_at"],
            "preference":data["mode"],"effective_vpn":data["effective"]["vpn"].as_bool(),"helper":{
                "installed":helper["installed"],"current":helper["current"],"authorization_available":helper["authorization_available"],"reason":helper["reason"]},
            "routed_session_count":count,"devices":devices,"note":"Redacted: names, identifiers, addresses, application details and raw logs omitted."})).unwrap()
    }
}
pub fn demo_snapshot() -> Value {
    json!({
        "mode":"wifi","mix":false,"dropped":[],"internet":"full","checked_at":null,"observation_warnings":[],
        "effective":{"device":"proton0","vpn":true,"physical_device":"wlan0","text":"Internet source: Wi-Fi → Proton VPN → Internet"},
        "devices":[{"device":"wlan0","type":"wifi","state":"connected","connection":"Home Wi-Fi","addresses":["192.168.1.2/24"],"connectivity":"full"},
            {"device":"enp3s0","type":"ethernet","state":"connected","connection":"Wired connection","carrier":true,"addresses":["192.168.10.2/24"],"connectivity":"none"},
            {"device":"proton0","type":"wireguard","state":"connected","connection":"Proton VPN","link_kind":"wireguard","addresses":[]}],
        "tunnels":[{"device":"proton0","connection":"Proton VPN","type":"wireguard","state":"connected"}],
        "details":"DEVICE    TYPE       STATE       CONNECTION\nwlan0     wifi       connected   Home Wi-Fi\nenp3s0    ethernet   connected   Wired connection\nproton0   wireguard  connected   Proton VPN"
    })
}
