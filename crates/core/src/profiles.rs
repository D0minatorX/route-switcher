use super::*;
use serde_json::Map;
use std::collections::BTreeSet;
type Profiles = Map<String, Value>;

fn builtins() -> Value {
    json!({
      "Automatic":{"mode":"system","apps":{},"require_vpn":false,"keep_apps":false,"description":"Restore saved system priorities. Clear app assignments."},
      "Gaming":{"mode":"wifi","apps":{},"require_vpn":false,"keep_apps":true,"description":"Prefer Wi-Fi internet; keep Ethernet for LAN. Keep app assignments."},
      "Work VPN":{"mode":"wifi","apps":{},"require_vpn":true,"keep_apps":true,"description":"Require an effective IPv4 VPN route; prefer Wi-Fi underneath. Keep app assignments."}
    })
}
fn validate(name: &str, mode: &str, apps: &Value) -> Outcome<()> {
    if name.trim().is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
        return Err("Use a profile name of 1–48 printable characters.".into());
    }
    if !matches!(mode, "system" | "wifi" | "ethernet") {
        return Err("Profiles support System, Wi-Fi or Ethernet preferences.".into());
    }
    if !apps.as_object().is_some_and(|a| {
        a.values()
            .all(|v| matches!(v.as_str(), Some("wifi" | "ethernet" | "vpn" | "direct")))
    }) {
        return Err("Invalid app assignments in profile.".into());
    }
    Ok(())
}
impl Service {
    fn store(&self) -> Outcome<(Profiles, BTreeSet<String>)> {
        let raw = read_json(&self.paths.config.join("profiles.json"), json!({}))?;
        let root = raw.as_object().ok_or("Invalid profiles file")?;
        if raw["version"] == 2 {
            let values = raw["profiles"]
                .as_object()
                .ok_or("Invalid profile definitions")?
                .clone();
            let deleted = match raw.get("deleted_defaults") {
                None => BTreeSet::new(),
                Some(v) => serde_json::from_value(v.clone()).map_err(err)?,
            };
            Ok((values, deleted))
        } else if raw["version"].is_number() {
            Err("Unsupported profiles file version".into())
        } else {
            Ok((root.clone(), BTreeSet::new()))
        }
    }
    fn write_profiles(
        &self,
        values: Profiles,
        deleted: BTreeSet<String>,
        marker: Option<&Value>,
    ) -> Outcome<()> {
        let collection = json!({"version":2,"profiles":values,"deleted_defaults":deleted});
        let mut files = vec![StagedSetting::new(
            self.paths.config.join("profiles.json"),
            Some(&collection),
        )?];
        if let Some(marker) = marker {
            files.push(StagedSetting::new(
                self.paths.config.join("active-profile.json"),
                Some(marker),
            )?);
        }
        StagedSetting::commit(&mut files)
    }
    pub fn profiles(&self) -> Outcome<Value> {
        let (values, deleted) = self.store()?;
        let mut result = builtins();
        for name in deleted {
            result.as_object_mut().unwrap().remove(&name);
        }
        for (name, mut profile) in values {
            let mode = profile["mode"].as_str().unwrap_or("");
            if validate(&name, mode, &profile["apps"]).is_err() {
                continue;
            }
            if profile.get("require_vpn").is_some_and(|v| !v.is_boolean())
                || profile.get("keep_apps").is_some_and(|v| !v.is_boolean())
            {
                continue;
            }
            profile["require_vpn"] = json!(profile["require_vpn"].as_bool().unwrap_or(false));
            profile["keep_apps"] = json!(profile["keep_apps"].as_bool().unwrap_or(false));
            if !profile["description"].is_string() {
                profile["description"] = "Saved preference and app assignments.".into();
            }
            result[name] = profile;
        }
        Ok(result)
    }
    pub fn active_profile(&self) -> Option<String> {
        let profiles = self.profiles().ok()?;
        let mode = self.saved_mode().ok()?;
        let apps = self.rules().ok()?;
        let marker = read_json(&self.paths.config.join("active-profile.json"), Value::Null).ok()?;
        if let Some(name) = marker["name"].as_str()
            && let Some(profile) = profiles.get(name)
            && profile["mode"] == mode
            && marker["mode"] == mode
            && marker["apps"] == apps
            && (profile["keep_apps"] == true || profile["apps"] == apps)
        {
            return Some(name.into());
        }
        let auto = &profiles["Automatic"];
        (mode == "system"
            && auto["mode"] == mode
            && auto["require_vpn"] == false
            && auto["keep_apps"] == false
            && auto["apps"] == apps
            && apps == json!({}))
        .then(|| "Automatic".into())
    }
    pub fn save_profile(&self, name: &str, require_vpn: bool) -> Outcome<()> {
        let _lock = self.lock()?;
        let apps = self.rules()?;
        let mode = self.saved_mode()?;
        validate(name, &mode, &apps)?;
        let name = name.trim();
        let (mut values, mut deleted) = self.store()?;
        values.insert(name.into(),json!({"mode":mode,"apps":apps,"require_vpn":require_vpn,"keep_apps":false,"description":"Saved preference and app assignments."}));
        deleted.remove(name);
        read_json(&self.paths.config.join("active-profile.json"), Value::Null)?;
        let marker = json!({"name":name,"mode":mode,"apps":apps});
        self.write_profiles(values, deleted, Some(&marker))
    }
    pub fn update_profile(
        &self,
        old: &str,
        name: &str,
        mode: &str,
        apps: Value,
        require_vpn: bool,
        keep_apps: bool,
    ) -> Outcome<()> {
        validate(name, mode, &apps)?;
        let name = name.trim();
        let _lock = self.lock()?;
        let all = self.profiles()?;
        if all.get(old).is_none() {
            return Err("This profile no longer exists.".into());
        }
        if old != name && all.get(name).is_some() {
            return Err("A profile with this name already exists.".into());
        }
        let (mut values, mut deleted) = self.store()?;
        values.remove(old);
        if old != name && builtins().get(old).is_some() {
            deleted.insert(old.into());
        }
        let priority = match mode {
            "wifi" => "Wi-Fi",
            "ethernet" => "Ethernet",
            _ => "system priorities",
        };
        let assignments = if keep_apps {
            "Keep current app assignments."
        } else {
            "Restore saved app assignments."
        };
        values.insert(name.into(),json!({"mode":mode,"apps":apps,"require_vpn":require_vpn,"keep_apps":keep_apps,"description":format!("Prefer {priority}. {assignments}")}));
        deleted.remove(name);
        let marker = self.paths.config.join("active-profile.json");
        let mut selection = read_json(&marker, Value::Null)?;
        if selection["name"] == old && old != name {
            selection["name"] = name.into();
            self.write_profiles(values, deleted, Some(&selection))
        } else {
            self.write_profiles(values, deleted, None)
        }
    }
    pub fn delete_profile(&self, name: &str) -> Outcome<()> {
        let _lock = self.lock()?;
        let (mut values, mut deleted) = self.store()?;
        values.remove(name);
        if builtins().get(name).is_some() {
            deleted.insert(name.into());
        }
        self.write_profiles(values, deleted, None)
    }
    pub fn apply_profile(&self, name: &str) -> Outcome<String> {
        let _lock = self.lock()?;
        let profiles = self.profiles()?;
        let p = profiles.get(name).ok_or("This profile no longer exists.")?;
        if p["require_vpn"] == true && self.snapshot()?["effective"]["vpn"] != true {
            return Err(
                "Connect a full-tunnel IPv4 VPN before applying this profile. Nothing changed."
                    .into(),
            );
        }
        let mode = p["mode"].as_str().ok_or("Invalid profile mode")?;
        // Read assignments before changing any host setting so a damaged file can be recovered.
        let mut apps = self.rules()?;
        let mut changes = Vec::new();
        if p["keep_apps"] != true {
            apps = p["apps"].clone();
            changes.push(StagedSetting::new(
                self.paths.config.join("apps.json"),
                Some(&apps),
            )?);
        }
        let marker = json!({"name":name,"mode":mode,"apps":apps});
        changes.push(StagedSetting::new(
            self.paths.config.join("active-profile.json"),
            Some(&marker),
        )?);
        let result = self.apply_locked(if mode == "system" { "restore" } else { mode }, changes)?;
        Ok(format!("{name} applied. {result}"))
    }
}
