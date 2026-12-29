//! Open Spotify on configured SSH hosts without changing playback.

use crate::{AppWindow, SpotifyState};
use serde::Deserialize;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Deserialize)]
pub(crate) struct Target {
    pub name: String,
    pub ssh: String,
    command: String,
    /// Optional Tailscale device name this launcher belongs to (for "Spotify on …" in the Deck).
    #[serde(default)]
    pub peer: Option<String>,
}

pub(crate) fn targets() -> Result<Vec<Target>, String> {
    let path = crate::settings::config_dir().join("spotify-launch.json");
    let config = match std::fs::read_to_string(&path) {
        Ok(config) => config,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let targets: Vec<Target> = serde_json::from_str(&config).map_err(|error| format!("{}: {error}", path.display()))?;
    if targets.iter().any(|target| {
        target.name.trim().is_empty()
            || target.ssh.is_empty()
            || target.ssh.starts_with('-')
            || target.ssh.chars().any(char::is_whitespace)
            || target.command.trim().is_empty()
    }) {
        return Err("Each Spotify launcher needs a name, SSH destination, and command".into());
    }
    Ok(targets)
}

pub(super) fn init(ui: &AppWindow, refresh_devices: impl Fn() + 'static) {
    let st = ui.global::<SpotifyState>();
    let configured = Rc::new(RefCell::new(Vec::<Target>::new()));
    let weak = ui.as_weak();
    let refresh_devices = Rc::new(refresh_devices);
    let refresh = refresh_devices.clone();
    st.on_refresh_devices(move || refresh());

    {
        let (configured, weak, refresh) = (configured.clone(), weak.clone(), refresh_devices.clone());
        st.on_open_devices(move || {
            let Some(ui) = weak.upgrade() else { return };
            let st = ui.global::<SpotifyState>();
            *configured.borrow_mut() = match targets() {
                Ok(targets) => {
                    st.set_launch_config_error(SharedString::new());
                    targets
                }
                Err(error) => {
                    eprintln!("spotify launch: {error}");
                    st.set_launch_config_error("Check spotify-launch.json on the tablet".into());
                    Vec::new()
                }
            };
            let names: Vec<SharedString> = configured.borrow().iter().map(|target| target.name.as_str().into()).collect();
            st.set_launch_targets(ModelRc::new(VecModel::from(names)));
            st.set_devices_open(true);
            refresh();
        });
    }

    st.on_launch_spotify(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let st = ui.global::<SpotifyState>();
        if st.get_launch_busy() {
            return;
        }
        let Some(target) = configured.borrow().get(index as usize).cloned() else { return };
        st.set_launch_busy(true);
        st.set_launch_status(format!("Opening Spotify on {}…", target.name).into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = open(&target);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let st = ui.global::<SpotifyState>();
                st.set_launch_busy(false);
                match result {
                    Ok(()) => {
                        st.set_launch_status(format!("Launch requested on {}", target.name).into());
                        let weak = ui.as_weak();
                        slint::Timer::single_shot(Duration::from_secs(2), move || {
                            if let Some(ui) = weak.upgrade() {
                                let st = ui.global::<SpotifyState>();
                                if st.get_devices_open() && !st.get_devices_loading() {
                                    st.invoke_refresh_devices();
                                }
                            }
                        });
                    }
                    Err(error) => {
                        eprintln!("spotify launch on {}: {error}", target.name);
                        st.set_launch_status(format!("Couldn’t open {}: {error}", target.name).into());
                    }
                }
            });
        });
    });
}

pub(crate) fn open(target: &Target) -> Result<(), String> {
    let output = Command::new("timeout")
        .args(["-k", "2s", "15s", "ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=7", "-o", "StrictHostKeyChecking=yes", "--"])
        .arg(&target.ssh)
        .arg(&target.command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(124 | 137) => Err("SSH launch timed out".into()),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail: String = stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim().chars().take(180).collect();
            if detail.is_empty() { Err(format!("SSH exited with {}", output.status)) } else { Err(detail) }
        }
    }
}
