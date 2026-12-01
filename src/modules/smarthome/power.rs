//! Configured Linux sleep over SSH and Wake-on-LAN on the tablet's LAN.
use serde::Deserialize;
use std::net::{Ipv4Addr, UdpSocket};
use std::process::{Command, Stdio};

#[derive(Deserialize)]
struct Target {
    peer: String,
    ssh: String,
    mac: String,
    broadcast: Ipv4Addr,
}

fn target(peer: &str) -> Result<Target, String> {
    let path = crate::settings::config_dir().join("tailscale-power.json");
    let text = std::fs::read_to_string(path)
        .map_err(|_| "Set up tailscale-power.json for this computer first".to_string())?;
    let targets: Vec<Target> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let t = targets
        .into_iter()
        .find(|t| t.peer == peer)
        .ok_or("Power controls aren't configured for this device")?;
    if t.ssh.is_empty() || t.ssh.starts_with('-') || t.ssh.chars().any(char::is_whitespace) {
        return Err("Invalid power SSH destination".into());
    }
    packet(&t.mac)?;
    Ok(t)
}

fn packet(mac: &str) -> Result<[u8; 102], String> {
    let bytes: Vec<u8> = mac
        .split(':')
        .map(|s| {
            if s.len() != 2 {
                return Err("Invalid MAC address".to_string());
            }
            u8::from_str_radix(s, 16).map_err(|_| "Invalid MAC address".to_string())
        })
        .collect::<Result<_, _>>()?;
    if bytes.len() != 6 {
        return Err("Invalid MAC address".into());
    }
    let mut packet = [255; 102];
    for chunk in packet[6..].chunks_mut(6) {
        chunk.copy_from_slice(&bytes);
    }
    Ok(packet)
}

fn ssh(destination: &str, remote: &str) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.args([
        "-k",
        "2s",
        "15s",
        "ssh",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=7",
        "-o",
        "StrictHostKeyChecking=yes",
        "--",
        destination,
        remote,
    ]);
    cmd
}

fn first_line(s: &str) -> String {
    let l = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed");
    l.chars().take(160).collect()
}

/// Send Wake-on-LAN for a configured peer (blocking; run off the UI thread).
pub(super) fn wake_peer(peer: &str) -> Result<&'static str, String> {
    let t = target(peer)?;
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.set_broadcast(true).map_err(|e| e.to_string())?;
    let bytes = packet(&t.mac)?;
    for _ in 0..3 {
        socket
            .send_to(&bytes, (t.broadcast, 9))
            .map_err(|e| e.to_string())?;
    }
    Ok("Wake signal sent · waiting for the computer to reconnect")
}

/// Suspend a configured peer over SSH (blocking; run off the UI thread).
pub(super) fn sleep_peer(peer: &str) -> Result<&'static str, String> {
    let t = target(peer)?;
    let out = ssh(&t.ssh, "systemctl suspend --no-block")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "Sleep failed: {}",
            first_line(&String::from_utf8_lossy(&out.stderr))
        ));
    }
    Ok("Sleep requested")
}

/// The SSH destination power controls use for a peer, if configured.
pub(super) fn ssh_destination(peer: &str) -> Option<String> {
    target(peer).ok().map(|t| t.ssh)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn magic_packet() {
        let p = packet("02:00:00:00:00:01").unwrap();
        assert_eq!(&p[..6], &[255; 6]);
        for chunk in p[6..].chunks(6) {
            assert_eq!(chunk, &[0x02, 0, 0, 0, 0, 0x01]);
        }
        for mac in ["", "00:11", "gg:11:22:33:44:55", "000:11:22:33:44:55"] {
            assert!(packet(mac).is_err());
        }
    }
}
