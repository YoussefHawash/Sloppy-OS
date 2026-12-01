//! Status bar (clock, battery, Wi-Fi), Settings page and power actions.

use crate::platform::power::ScreenPower;
use crate::settings::{Settings, TIMEOUTS};
use crate::{AppState, AppWindow, RestartStatus};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

fn strftime(fmt: &str) -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let mut buf = [0u8; 64];
        let cfmt = std::ffi::CString::new(fmt).unwrap();
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), cfmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).trim().to_string()
    }
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

struct Battery {
    percent: i32,
    charging: bool,
    detail: String,
}

fn battery() -> Option<Battery> {
    let dir = std::fs::read_dir("/sys/class/power_supply")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| read(&p.join("type").to_string_lossy()).as_deref() == Some("Battery"))?;
    let get = |f: &str| read(&dir.join(f).to_string_lossy());
    let percent: i32 = get("capacity")?.parse().ok()?;
    let status = get("status").unwrap_or_default();
    let current_ma = get("current_now").and_then(|c| c.parse::<i64>().ok()).map(|ua| ua / 1000);
    let charging = status == "Charging" && current_ma.is_none_or(|c| c > 0);
    let detail = match current_ma {
        Some(c) if status == "Charging" && c < 0 => {
            format!("{percent}%  ·  plugged in but draining {} mA (the charger gives less than the tablet uses)", -c)
        }
        Some(c) if c < 0 => format!("{percent}%  ·  using {} mA", -c),
        Some(c) => format!("{percent}%  ·  {status}  ·  +{c} mA"),
        None => format!("{percent}%  ·  {status}"),
    };
    Some(Battery { percent, charging, detail })
}

fn wifi_up() -> bool {
    read("/sys/class/net/wlan0/operstate").as_deref() == Some("up")
}

fn bars(signal: i32) -> i32 {
    match signal {
        s if s >= 75 => 4,
        s if s >= 55 => 3,
        s if s >= 35 => 2,
        s if s >= 15 => 1,
        _ => 0,
    }
}

/// (ssid, ip, signal %) of the connected network.
fn wifi_details() -> (String, String, i32) {
    let out = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    };
    // Cached scan results; no rescan (that would cost power and airtime).
    let (ssid, signal) = out("nmcli", &["-t", "-f", "active,signal,ssid", "dev", "wifi", "list", "ifname", "wlan0", "--rescan", "no"])
        .lines()
        .map(super::wifi::terse_fields)
        .find_map(|fields| {
            let [active, signal, ssid] = fields.as_slice() else { return None };
            (active == "yes").then(|| (ssid.clone(), signal.parse().unwrap_or(0)))
        })
        .unwrap_or_default();
    let ip = out("ip", &["-4", "-o", "addr", "show", "dev", "wlan0"])
        .split_whitespace()
        .skip_while(|w| *w != "inet")
        .nth(1)
        .map(|a| a.split('/').next().unwrap_or("").to_string())
        .unwrap_or_default();
    (ssid, ip, signal)
}

pub(super) fn refresh_wifi_status(ui: &AppWindow) {
    if !wifi_up() {
        ui.global::<AppState>().set_wifi(-1);
    }
    // nmcli/ip are processes: run them off the UI thread.
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let (ssid, ip, signal) = wifi_details();
        let up = wifi_up() && !ip.is_empty();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let app = ui.global::<AppState>();
            app.set_wifi(if up { bars(signal) } else { -1 });
            app.set_wifi_name(ssid.into());
            app.set_ip(ip.into());
        });
    });
}

fn power_action(action: &str) -> bool {
    eprintln!("power: {action}");
    // Allowed without a password by /etc/sudoers.d/assistant.
    match std::process::Command::new("sudo").args(["-n", "/usr/bin/systemctl", action]).status() {
        Ok(s) if s.success() => true,
        other => {
            eprintln!("power: systemctl {action} failed: {other:?}");
            false
        }
    }
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>, settings: Settings) {
    let app = ui.global::<AppState>();
    let settings = Rc::new(RefCell::new(settings));

    app.set_brightness(screen.brightness());
    app.set_timeout_index(settings.borrow().timeout_index as i32);

    {
        let (screen, weak) = (screen.clone(), ui.as_weak());
        app.on_set_brightness(move |v| {
            screen.set_brightness(v);
            if let Some(ui) = weak.upgrade() {
                ui.global::<AppState>().set_brightness(screen.brightness());
            }
        });
    }
    {
        // Writing the settings file is slow on this eMMC: only when the finger lifts.
        let (screen, settings) = (screen.clone(), settings.clone());
        app.on_save_brightness(move || {
            settings.borrow_mut().brightness = Some(screen.brightness());
            settings.borrow().save();
        });
    }
    {
        let (screen, settings, weak) = (screen.clone(), settings.clone(), ui.as_weak());
        app.on_set_timeout(move |i| {
            let i = (i.max(0) as usize).min(TIMEOUTS.len() - 1);
            settings.borrow_mut().timeout_index = i;
            settings.borrow().save();
            screen.set_timeout(settings.borrow().timeout());
            if let Some(ui) = weak.upgrade() {
                ui.global::<AppState>().set_timeout_index(i as i32);
            }
        });
    }
    {
        let screen = screen.clone();
        app.on_screen_off(move || screen.set_on(false));
    }
    app.on_power_off(|| {
        std::thread::spawn(|| power_action("poweroff"));
    });
    {
        let weak = ui.as_weak();
        app.on_reboot(move || {
            let Some(ui) = weak.upgrade() else { return };
            let app = ui.global::<AppState>();
            if app.get_restart_status() != RestartStatus::Idle {
                return;
            }
            app.set_power_menu_open(false);
            app.set_restart_status(RestartStatus::Restarting);
            let weak = weak.clone();
            // Let the framebuffer show the message before systemd stops the assistant.
            Timer::single_shot(Duration::from_millis(300), move || {
                std::thread::spawn(move || {
                    if !power_action("reboot") {
                        let _ = weak.upgrade_in_event_loop(|ui| {
                            ui.global::<AppState>().set_restart_status(RestartStatus::Failed);
                        });
                    }
                });
            });
        });
    }
    {
        // Home button: back to the launcher, closing menus.
        let weak = ui.as_weak();
        screen.on_button(move |b| {
            if b != crate::platform::power::Button::Home {
                return;
            }
            if let Some(ui) = weak.upgrade() {
                let app = ui.global::<AppState>();
                app.set_power_menu_open(false);
                app.invoke_open("home".into());
                ui.global::<crate::SpotifyState>().set_devices_open(false);
            }
        });
    }
    {
        let weak = ui.as_weak();
        screen.on_power_menu(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<AppState>().set_power_menu_open(true);
            }
        });
    }

    // Clock every second, battery and Wi-Fi every 10 s; all paused while the screen is off.
    // One worker and one queued request: a stuck sysfs read must never block
    // rendering/input or spawn an unbounded number of blocked threads.
    let (battery_tx, battery_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("battery-status".into()).spawn(move || {
        while battery_rx.recv().is_ok() {
            if result_tx.send(battery()).is_err() { break; }
        }
    }).expect("spawn battery worker");
    let refresh_status = {
        let weak = ui.as_weak();
        move |full: bool| {
            let Some(ui) = weak.upgrade() else { return };
            let app = ui.global::<AppState>();
            app.set_clock(strftime("%-I:%M").into());
            app.set_ampm(strftime("%p").into());
            app.set_date(strftime("%A, %-d %B").into());
            if let Some(Some(b)) = result_rx.try_iter().last() {
                app.set_battery(b.percent);
                app.set_charging(b.charging);
                app.set_battery_detail(b.detail.into());
            }
            if !full {
                return;
            }
            let _ = battery_tx.try_send(());
            refresh_wifi_status(&ui);
        }
    };
    refresh_status(true);

    let clock = Rc::new(Timer::default());
    let status = Rc::new(Timer::default());
    let start = {
        let (clock, status, refresh) = (clock.clone(), status.clone(), Rc::new(refresh_status));
        move || {
            let r = refresh.clone();
            clock.start(TimerMode::Repeated, Duration::from_secs(1), move || r(false));
            let r = refresh.clone();
            status.start(TimerMode::Repeated, Duration::from_secs(10), move || r(true));
            refresh(true);
        }
    };
    start();
    screen.on_change(move |on| {
        if on {
            start();
        } else {
            clock.stop();
            status.stop();
        }
    });
}
