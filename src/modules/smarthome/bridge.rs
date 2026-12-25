//! `assistant home-bridge <socket>`: Smart Home for the web app, without a screen.
//!
//! The web server is sandboxed and holds no keys. It asks this process, over a Unix
//! socket only it can open, for a short list of fixed actions on devices that are
//! already configured. One connection carries one JSON line each way:
//!
//!   {"op":"state"}                                      -> {"switches":[…],"devices":[…],…}
//!   {"op":"switch","device":"…","dp":"1","on":true}     -> {"on":true}
//!   {"op":"spotify"|"sleep"|"wake","device":"…"}        -> {"message":"…"}
//!
//! Failures answer {"error":"…"}. The switches stay connected only while somebody is
//! asking; without requests for a while the connections close.

use super::{apply, fetch_peers, iot, kind, launch, os_name, power, switches_of, Peer, Switch, CONFIRM};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Keep the switches connected this long after the last request.
const IDLE: Duration = Duration::from_secs(45);
/// How old the list of tailnet devices may be.
const PEERS_FRESH: Duration = Duration::from_secs(4);
const MAX_REQUEST: u64 = 4096;

#[derive(Default)]
struct Peers {
    list: Vec<Peer>,
    error: String,
    at: Option<Instant>,
}

struct Bridge {
    switches: Mutex<Vec<Switch>>,
    /// Signalled whenever a switch reports something.
    changed: Condvar,
    config_error: String,
    peers: Mutex<Peers>,
    /// Devices with an action running.
    busy: Mutex<HashSet<String>>,
    /// One switch command at a time, so every confirmation belongs to its own request.
    switching: Mutex<()>,
    last_request: Mutex<Instant>,
}

pub fn run(args: &[String]) {
    let [path] = args else {
        eprintln!("usage: assistant home-bridge <socket>");
        std::process::exit(2);
    };
    let (devices, config_error) = match iot::load() {
        Ok(d) => (d, String::new()),
        Err(e) => (Vec::new(), e),
    };
    let bridge = Arc::new(Bridge {
        switches: Mutex::new(switches_of(&devices)),
        changed: Condvar::new(),
        config_error,
        peers: Mutex::default(),
        busy: Mutex::default(),
        switching: Mutex::new(()),
        last_request: Mutex::new(Instant::now()),
    });
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).unwrap_or_else(|e| {
        eprintln!("home-bridge: {path}: {e}");
        std::process::exit(1);
    });
    {
        let b = bridge.clone();
        iot::start(devices, false, move |ev| {
            apply(&mut b.switches.lock().unwrap(), ev);
            b.changed.notify_all();
        });
    }
    {
        let b = bridge.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            // Held while deciding, so a request arriving now can't be switched off again.
            let last = b.last_request.lock().unwrap();
            if last.elapsed() > IDLE {
                iot::set_active(false);
            }
        });
    }
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let b = bridge.clone();
                std::thread::spawn(move || b.serve(s));
            }
            Err(e) => {
                eprintln!("home-bridge: {e}");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

impl Bridge {
    fn serve(&self, stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        if BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line).is_err() {
            return;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(request) => self.answer(&request).unwrap_or_else(|e| json!({ "error": e })),
            Err(_) => json!({ "error": "Bad request" }),
        };
        let _ = (&stream).write_all(format!("{answer}\n").as_bytes());
    }

    fn answer(&self, r: &Value) -> Result<Value, String> {
        {
            let mut last = self.last_request.lock().unwrap();
            *last = Instant::now();
            iot::set_active(true);
        }
        let text = |k: &str| r[k].as_str().ok_or_else(|| "Bad request".to_string());
        match text("op")? {
            "state" => Ok(self.state()),
            "switch" => self.switch(text("device")?, text("dp")?, r["on"].as_bool().ok_or("Bad request")?),
            op @ ("spotify" | "sleep" | "wake") => self.act(op, text("device")?),
            _ => Err("Bad request".into()),
        }
    }

    fn peers(&self) -> (Vec<Peer>, String) {
        let mut p = self.peers.lock().unwrap();
        if p.at.is_none_or(|t| t.elapsed() > PEERS_FRESH) {
            match fetch_peers() {
                Ok(list) => (p.list, p.error) = (list, String::new()),
                Err(e) => p.error = e,
            }
            p.at = Some(Instant::now());
        }
        (p.list.clone(), p.error.clone())
    }

    fn state(&self) -> Value {
        let (peers, error) = self.peers();
        let busy = self.busy.lock().unwrap().clone();
        let switches: Vec<Value> = self
            .switches
            .lock()
            .unwrap()
            .iter()
            .map(|s| json!({ "device": s.device, "dp": s.dp, "name": s.name, "on": s.confirmed, "online": s.online, "error": s.error }))
            .collect();
        let devices: Vec<Value> = peers.iter().map(|p| describe(p, busy.contains(&p.id))).collect();
        json!({ "switches": switches, "switchError": self.config_error, "devices": devices, "deviceError": error })
    }

    fn switch(&self, device: &str, dp: &str, on: bool) -> Result<Value, String> {
        let _turn = self.switching.lock().unwrap();
        let this = |s: &&mut Switch| s.device == device && s.dp == dp;
        let mut all = self.switches.lock().unwrap();
        if !all.iter().any(|s| s.device == device && s.dp == dp) {
            return Err("That light isn't set up".into());
        }
        // The first request after a quiet time has to wait for the connection.
        (all, _) = self
            .changed
            .wait_timeout_while(all, Duration::from_secs(8), |l| !l.iter_mut().find(this).is_some_and(|s| s.online))
            .unwrap();
        let s = all.iter_mut().find(this).ok_or("That light isn't set up")?;
        if !s.online {
            return Err(if s.error.is_empty() { format!("{} isn't connected", s.name) } else { s.error.clone() });
        }
        let name = s.name.clone();
        drop(all);
        iot::set(device, dp, Value::Bool(on)).map_err(|e| format!("Couldn't switch {name}: {e}"))?;
        // Wait for the state itself, not for the next report: right after connecting,
        // that one may still tell the state from before the command.
        let waiting = |l: &mut Vec<Switch>| l.iter_mut().find(this).is_some_and(|s| s.online && s.confirmed != Some(on));
        let (all, late) = self.changed.wait_timeout_while(self.switches.lock().unwrap(), CONFIRM, waiting).unwrap();
        drop(all);
        if late.timed_out() {
            let _ = iot::query(device);
        }
        let mut all = self.changed.wait_timeout_while(self.switches.lock().unwrap(), Duration::from_secs(3), waiting).unwrap().0;
        match all.iter_mut().find(this) {
            Some(s) if s.online && s.confirmed == Some(on) => Ok(json!({ "on": on })),
            _ => Err(format!("No answer from {name}")),
        }
    }

    fn act(&self, op: &str, id: &str) -> Result<Value, String> {
        let p = self.peers().0.into_iter().find(|p| p.id == id).ok_or("That device isn't on your tailnet")?;
        if !self.busy.lock().unwrap().insert(p.id.clone()) {
            return Err(format!("{} is still busy with the last action", p.name));
        }
        let result = match op {
            "sleep" => power::sleep_peer(&p.name).map(|_| format!("{} is going to sleep", p.name)),
            "wake" => power::wake_peer(&p.name).map(|_| format!("Wake signal sent to {}", p.name)),
            _ => match &p.spotify {
                None => Err(format!("Spotify isn't set up for {}", p.name)),
                Some(t) => launch::open(t)
                    .map(|()| format!("Spotify is opening on {}", p.name))
                    .map_err(|e| format!("Couldn't open Spotify on {}: {e}", p.name)),
            },
        };
        self.busy.lock().unwrap().remove(&p.id);
        self.peers.lock().unwrap().at = None;
        result.map(|m| json!({ "message": m }))
    }
}

/// A device for the page: what it is and which actions exist for it right now. SSH
/// destinations, addresses and MACs stay here.
fn describe(p: &Peer, busy: bool) -> Value {
    let power = p.power_ssh.is_some();
    json!({
        "id": p.id, "name": p.name, "kind": kind(p), "os": os_name(&p.os), "online": p.online,
        "seen": p.last_seen, "busy": busy,
        "spotify": p.online && p.spotify.is_some(),
        "sleep": power && p.online, "wake": power && !p.online,
        "ssh": p.online && (power || p.tailscale_ssh),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> Bridge {
        let peer = Peer {
            id: "n1".into(), name: "desk".into(), dns: "desk.example.ts.net".into(), os: "linux".into(), online: true,
            ip: "192.0.2.1".into(), last_seen: None, tailscale_ssh: false, power_ssh: Some("secret-host".into()), spotify: None,
        };
        Bridge {
            switches: Mutex::default(),
            changed: Condvar::new(),
            config_error: String::new(),
            peers: Mutex::new(Peers { list: vec![peer], error: String::new(), at: Some(Instant::now()) }),
            busy: Mutex::default(),
            switching: Mutex::new(()),
            last_request: Mutex::new(Instant::now()),
        }
    }

    #[test]
    fn state_tells_actions_but_not_addresses() {
        let v = bridge().answer(&json!({ "op": "state" })).unwrap();
        let d = &v["devices"][0];
        assert_eq!((&d["sleep"], &d["wake"], &d["ssh"], &d["spotify"]), (&json!(true), &json!(false), &json!(true), &json!(false)));
        assert!(!v.to_string().contains("secret-host") && !v.to_string().contains("192.0.2.1"));
    }

    #[test]
    fn only_known_requests_and_devices() {
        let b = bridge();
        for r in [json!({}), json!([]), json!({ "op": "run", "device": "n1" }), json!({ "op": "sleep" }), json!({ "op": "sleep", "device": "desk" }),
                  json!({ "op": "spotify", "device": "n1" }), json!({ "op": "switch", "device": "x", "dp": "1", "on": true }), json!({ "op": "switch", "device": "x", "dp": "1" })] {
            assert!(b.answer(&r).is_err(), "{r}");
        }
        let b = bridge();
        b.busy.lock().unwrap().insert("n1".into());
        assert!(b.answer(&json!({ "op": "wake", "device": "n1" })).unwrap_err().contains("busy"));
    }
}
