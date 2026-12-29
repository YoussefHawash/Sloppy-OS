//! The connection to the PC: `ssh <pc> .local/bin/sloppy-link` (pc/sloppy_link.py), which
//! answers JSON lines. One connection is kept while the Deck or the assistant is in use,
//! because connecting takes 2–3 s. Everything here blocks: call it off the UI thread.
//!
//! ~/.config/assistant/link.json: {"name": "PC", "ssh": "t3-pc"}

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Reply = Result<Value, String>;
type Pending = Arc<Mutex<Option<HashMap<u64, Sender<Reply>>>>>;

#[derive(Clone, Deserialize)]
pub struct Pc {
    pub name: String,
    ssh: String,
    /// The PC's name on the tailnet, to know when it is awake.
    pub peer: Option<String>,
}

struct Conn {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    /// Requests waiting for an answer; None once the connection has ended.
    pending: Pending,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.lock().unwrap().kill();
    }
}

/// Held while connecting, so callers share one connection.
static CONN: Mutex<Option<Conn>> = Mutex::new(None);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Last answer to "hello" (apps, commands, …), kept while the PC is away.
static HELLO: Mutex<Option<Value>> = Mutex::new(None);

pub fn config() -> Result<Pc, String> {
    let path = crate::settings::config_dir().join("link.json");
    let text = std::fs::read_to_string(&path).map_err(|_| "No PC is set up yet (link.json)".to_string())?;
    let pc: Pc = serde_json::from_str(&text).map_err(|e| format!("link.json: {e}"))?;
    if pc.ssh.is_empty() || pc.ssh.starts_with('-') || pc.ssh.chars().any(char::is_whitespace) {
        return Err("link.json: bad SSH destination".into());
    }
    Ok(pc)
}

pub fn hello() -> Option<Value> {
    HELLO.lock().unwrap().clone()
}

fn connect(pc: &Pc) -> Result<Conn, String> {
    let mut child = Command::new("ssh")
        .args(["-T", "-C", "-o", "BatchMode=yes", "-o", "ConnectTimeout=7", "-o", "StrictHostKeyChecking=yes"])
        .args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3", "--"])
        .args([&pc.ssh, ".local/bin/sloppy-link"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let (stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    // Keep reading stderr so the other side never blocks on it; the last line explains a failure.
    let complaint = std::thread::spawn(move || BufReader::new(stderr).lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()).last());
    let conn = Conn { stdin: Arc::new(Mutex::new(stdin)), child: Arc::new(Mutex::new(child)), pending: Arc::new(Mutex::new(Some(HashMap::new()))) };
    let (pending, child, name) = (conn.pending.clone(), conn.child.clone(), pc.name.clone());
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let tx = v["id"].as_u64().and_then(|id| pending.lock().unwrap().as_mut()?.remove(&id));
            if let Some(tx) = tx {
                let _ = tx.send(match v["error"].as_str() {
                    Some(e) => Err(e.into()),
                    None => Ok(v["ok"].clone()),
                });
            }
        }
        let waiting = pending.lock().unwrap().take();
        let _ = child.lock().unwrap().kill();
        let code = child.lock().unwrap().wait().ok().and_then(|s| s.code());
        let said = complaint.join().ok().flatten().unwrap_or_default();
        eprintln!("link: closed ({code:?}) {said}");
        let why = match code {
            Some(127) => format!("Sloppy Link isn't installed on {name}"),
            _ => format!("{name} can't be reached"),
        };
        for tx in waiting.into_iter().flat_map(HashMap::into_values) {
            let _ = tx.send(Err(why.clone()));
        }
    });
    let v = conn.ask(json!({ "op": "hello" }), Duration::from_secs(20), &pc.name)?;
    eprintln!("link: connected to {}", pc.name);
    *HELLO.lock().unwrap() = Some(v);
    Ok(conn)
}

struct Line {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
}

impl Line {
    fn ask(&self, mut body: Value, limit: Duration, name: &str) -> Reply {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        body["id"] = id.into();
        let (tx, rx) = mpsc::channel();
        let gone = || format!("{name} can't be reached");
        self.pending.lock().unwrap().as_mut().ok_or_else(gone)?.insert(id, tx);
        let sent = self.stdin.lock().unwrap().write_all(format!("{body}\n").as_bytes());
        if sent.is_err() {
            return Err(gone());
        }
        rx.recv_timeout(limit).unwrap_or_else(|e| {
            if let Some(p) = self.pending.lock().unwrap().as_mut() {
                p.remove(&id);
            }
            Err(if e == RecvTimeoutError::Timeout { format!("{name} took too long to answer") } else { gone() })
        })
    }
}

impl Conn {
    fn line(&self) -> Line {
        Line { stdin: self.stdin.clone(), pending: self.pending.clone() }
    }
    fn ask(&self, body: Value, limit: Duration, name: &str) -> Reply {
        self.line().ask(body, limit, name)
    }
    fn alive(&self) -> bool {
        self.pending.lock().unwrap().is_some()
    }
}

/// Ask the PC, connecting first if needed.
pub fn request(body: Value, limit: Duration) -> Reply {
    let pc = config()?;
    let line = {
        let mut conn = CONN.lock().unwrap();
        if !conn.as_ref().is_some_and(Conn::alive) {
            *conn = None;
            *conn = Some(connect(&pc)?);
        }
        conn.as_ref().unwrap().line()
    };
    line.ask(body, limit, &pc.name)
}

/// The same for a PC that is still waking up: keep trying to connect for `patience`.
pub fn request_when_awake(body: Value, limit: Duration, patience: Duration) -> Reply {
    let until = Instant::now() + patience;
    while !connected() && Instant::now() < until {
        if request(json!({ "op": "hello" }), Duration::from_secs(10)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    request(body, limit)
}

pub fn connected() -> bool {
    // A held lock means somebody is connecting right now.
    CONN.try_lock().is_ok_and(|c| c.as_ref().is_some_and(Conn::alive))
}

/// Hang up if nothing is being asked.
pub fn close_idle() {
    if let Ok(mut c) = CONN.try_lock() {
        if c.as_ref().is_some_and(|c| c.pending.lock().unwrap().as_ref().is_none_or(HashMap::is_empty)) {
            *c = None;
        }
    }
}
