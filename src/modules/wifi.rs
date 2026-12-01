//! Wi-Fi Settings. NetworkManager owns the connection and its saved credentials.

use crate::{AppWindow, WifiNetwork, WifiState};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::io::{self, Write};
use std::process::{Command, Stdio};

const HELPER: &str = "/usr/local/libexec/assistant-wifi";

/// Nmcli separates terse fields with colons and escapes colons and backslashes.
pub(super) fn terse_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut escaped = false;
    for ch in line.chars() {
        match (escaped, ch) {
            (false, '\\') => escaped = true,
            (false, ':') => fields.push(String::new()),
            _ => {
                fields.last_mut().unwrap().push(ch);
                escaped = false;
            }
        }
    }
    fields
}

fn parse_networks(output: &str) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();
    for line in output.lines() {
        let fields = terse_fields(line);
        let [active, bssid, ssid, signal, security] = fields.as_slice() else {
            continue;
        };
        if ssid.is_empty() || bssid.is_empty() {
            continue;
        }
        let open = security.is_empty() || security == "--";
        let needs_password = !open && !security.starts_with("OWE");
        let supported = !needs_password
            || (!security.contains("802.1X")
                && !security.contains("Suite-B")
                && (security.contains("WPA") || security == "WEP"));
        networks.push(WifiNetwork {
            ssid: ssid.into(),
            bssid: bssid.into(),
            security: if open { "Open" } else { security }.into(),
            signal: signal.parse::<i32>().unwrap_or(0).clamp(0, 100),
            active: active == "yes",
            needs_password,
            supported,
        });
    }
    // Keep the connected access point or, otherwise, the strongest one per network.
    networks.sort_by_key(|n| std::cmp::Reverse((n.active, n.signal)));
    let mut seen = std::collections::HashSet::new();
    networks.retain(|n| seen.insert((n.ssid.clone(), n.security.clone())));
    networks
}

fn cached_networks() -> io::Result<Vec<WifiNetwork>> {
    let output = Command::new("/usr/bin/nmcli")
        .env("LC_ALL", "C.UTF-8")
        .args([
            "--colors", "no", "--terse", "--fields", "ACTIVE,BSSID,SSID,SIGNAL,SECURITY",
            "device", "wifi", "list", "ifname", "wlan0", "--rescan", "no",
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("could not read NetworkManager's Wi-Fi list"));
    }
    Ok(parse_networks(&String::from_utf8_lossy(&output.stdout)))
}

fn scan() -> Result<Vec<WifiNetwork>, &'static str> {
    let output = Command::new("/usr/bin/sudo")
        .args(["-n", HELPER, "scan"])
        .output()
        .map_err(|_| "Could not start the Wi-Fi scan.")?;
    if output.status.success() {
        Ok(parse_networks(&String::from_utf8_lossy(&output.stdout)))
    } else if output.status.code() == Some(1) {
        Err("Could not scan. Check that the Assistant Wi-Fi helper is installed.")
    } else {
        Err("Could not scan for networks. Check that Wi-Fi is enabled and try again.")
    }
}

fn join(bssid: &str, password: &str) -> Result<(), &'static str> {
    if password.contains(['\r', '\n', '\0']) {
        return Err("The Wi-Fi password contains an unsupported character.");
    }
    let mut child = Command::new("/usr/bin/sudo")
        .args(["-n", HELPER, "join"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start the Wi-Fi connection.")?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing Wi-Fi helper stdin"))
        .and_then(|mut stdin| writeln!(stdin, "{bssid}\n{password}"));
    match (child.wait().ok().and_then(|status| status.code()), sent) {
        (Some(0), Ok(())) => Ok(()),
        (Some(1), _) => Err("Could not connect. Check that the Assistant Wi-Fi helper is installed."),
        (Some(2), _) => Err("Could not use that Wi-Fi password or access point."),
        (Some(10), _) => Err("The network is no longer available. Go back and scan again."),
        _ if password.is_empty() => Err("Could not connect. Check the signal and try again."),
        _ => Err("Could not connect. Check the password and signal, then try again."),
    }
}

pub(super) fn init(ui: &AppWindow) {
    let wifi = ui.global::<WifiState>();
    wifi.on_remove_last(|password| {
        let mut password = password.to_string();
        password.pop();
        password.into()
    });

    let weak = ui.as_weak();
    wifi.on_scan(move || {
        let Some(ui) = weak.upgrade() else { return };
        let wifi = ui.global::<WifiState>();
        if wifi.get_busy() {
            return;
        }
        wifi.set_busy(true);
        wifi.set_joined(false);
        wifi.set_status("Scanning for networks…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = scan();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let wifi = ui.global::<WifiState>();
                match result {
                    Ok(networks) => {
                        wifi.set_status(if networks.is_empty() { "No networks found." } else { "" }.into());
                        wifi.set_networks(ModelRc::new(VecModel::from(networks)));
                    }
                    Err(message) => wifi.set_status(message.into()),
                }
                wifi.set_busy(false);
            });
        });
    });

    let weak = ui.as_weak();
    wifi.on_join(move |bssid, password| {
        let Some(ui) = weak.upgrade() else { return };
        let wifi = ui.global::<WifiState>();
        if wifi.get_busy() {
            return;
        }
        wifi.set_busy(true);
        wifi.set_joined(false);
        wifi.set_status("Connecting…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = join(&bssid, &password);
            drop(password);
            let networks = result.is_ok().then(cached_networks).and_then(Result::ok);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let wifi = ui.global::<WifiState>();
                match result {
                    Ok(()) => {
                        if let Some(networks) = networks {
                            wifi.set_networks(ModelRc::new(VecModel::from(networks)));
                        }
                        wifi.set_status("Connected.".into());
                        wifi.set_joined(true);
                    }
                    Err(message) => wifi.set_status(message.into()),
                }
                super::system::refresh_wifi_status(&ui);
                wifi.set_busy(false);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_keeps_active_access_point_and_unescapes_names() {
        let networks = parse_networks(concat!(
            r"no:11\:22\:33\:44\:55\:66:Home\:Lab\\5G:96:WPA2 WPA3", "\n",
            r"yes:11\:22\:33\:44\:55\:67:Home\:Lab\\5G:47:WPA2 WPA3", "\n",
            r"no:11\:22\:33\:44\:55\:68:Cafe:78:", "\n",
            r"no:11\:22\:33\:44\:55\:69:Office:61:WPA2 802.1X", "\n",
            r"no:11\:22\:33\:44\:55\:70::45:WPA2", "\n",
        ));
        assert_eq!(networks.len(), 3);
        assert_eq!(networks[0].ssid.as_str(), r"Home:Lab\5G");
        assert_eq!(networks[0].bssid.as_str(), "11:22:33:44:55:67");
        assert!(networks[0].needs_password && networks[0].supported);
        assert!(!networks[1].needs_password && networks[1].supported);
        assert!(!networks[2].supported);
    }
}
