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
    let output = Command::new("pkexec")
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
}

pub fn listing() -> Result<String, String> {
    let output = Command::new("pkexec")
        .args(["/usr/sbin/ufw", "status", "numbered"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
pub fn rule_number(line: &str) -> Option<u32> {
    let rest = line.trim().strip_prefix('[')?;
    let number = rest.split_once(']')?.0.trim().parse::<u32>().ok()?;
    (number > 0).then_some(number)
}
pub fn remove(number: u32, snapshot: &str) -> Result<String, String> {
    if listing()? != snapshot {
        return Err("Firewall rules changed. Refresh the list before removing a rule.".into());
    }
    let output = Command::new("pkexec")
        .args(["/usr/sbin/ufw", "--force", "delete", &number.to_string()])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok("Rule removed. Refresh the list to see current rules.".into())
}

#[cfg(test)]
mod listing_tests {
    #[test]
    fn accepts_only_numbered_rules() {
        assert_eq!(
            super::rule_number("[ 12] Anywhere ALLOW IN 192.0.2.1"),
            Some(12)
        );
        for line in ["Status: active", "[0] bad", "[x] bad", "Anywhere"] {
            assert_eq!(super::rule_number(line), None);
        }
    }
}
