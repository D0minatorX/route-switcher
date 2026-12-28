use std::{net::IpAddr, process::Command};

pub fn apply(ip: &str, action: &str) -> Result<String, String> {
    let ip: IpAddr = ip
        .trim()
        .parse()
        .map_err(|_| "Enter a valid IPv4 or IPv6 address")?;
    if !matches!(action, "allow" | "deny" | "remove-allow" | "remove-deny") {
        return Err("Invalid firewall action".into());
    }
    let mut args = vec!["/usr/sbin/ufw".to_owned()];
    if action.starts_with("remove-") {
        args.extend(["--force".into(), "delete".into()]);
    }
    args.extend([
        action.trim_start_matches("remove-").into(),
        "in".into(),
        "from".into(),
        ip.to_string(),
        "to".into(),
        "any".into(),
        "comment".into(),
        "Route Switcher".into(),
    ]);
    let output = Command::new("/usr/bin/pkexec")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(format!(
            "UFW operation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub fn listing() -> Result<String, String> {
    let output = Command::new("/usr/bin/pkexec")
        .args(["/usr/sbin/ufw", "status", "numbered"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
/// Parses a numbered UFW listing line created by this app into its address and
/// action, so removal can target the rule itself instead of a volatile number.
pub fn rule_spec(line: &str) -> Option<(IpAddr, &'static str)> {
    let (_, rest) = line.trim().strip_prefix('[')?.split_once(']')?;
    if !rest.contains("# Route Switcher") {
        return None;
    }
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let at = tokens.iter().position(|t| matches!(*t, "ALLOW" | "DENY"))?;
    let action = if tokens[at] == "ALLOW" {
        "remove-allow"
    } else {
        "remove-deny"
    };
    if tokens.get(at + 1) != Some(&"IN") {
        return None;
    }
    let ip = tokens.get(at + 2)?.parse().ok()?;
    Some((ip, action))
}
pub fn remove(ip: IpAddr, action: &str) -> Result<String, String> {
    apply(&ip.to_string(), action)?;
    Ok("Rule removed. Refresh the list to see current rules.".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_invalid_addresses_before_authorization() {
        for ip in ["", "example.com", "1.2.3.4; reboot", "192.168.1.0/24"] {
            assert!(super::apply(ip, "allow").is_err());
        }
    }
    #[test]
    fn rejects_unknown_actions_before_authorization() {
        assert!(super::apply("::1", "disable").is_err());
    }
    #[test]
    fn parses_only_own_rules() {
        let (ip, action) = super::rule_spec(
            "[ 2] Anywhere                   ALLOW IN    192.0.2.1                  # Route Switcher",
        )
        .unwrap();
        assert_eq!(ip.to_string(), "192.0.2.1");
        assert_eq!(action, "remove-allow");
        assert!(super::rule_spec("[ 3] Anywhere ALLOW IN 192.0.2.1").is_none());
        assert!(super::rule_spec("Status: active").is_none());
        assert!(super::rule_spec("[ 1] 22/tcp ALLOW IN Anywhere # Route Switcher").is_none());
    }
}
