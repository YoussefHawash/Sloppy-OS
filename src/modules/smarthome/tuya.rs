//! Tuya's local LAN protocol, version 3.5 (the "6699" frame), as spoken by Tuya /
//! Smart Life Wi-Fi switches on TCP 6668. Reference: tinytuya (core/XenonDevice.py,
//! core/message_helper.py).
//!
//! Frame: 00 00 66 99 | 00 00 | seq u32 | cmd u32 | len u32 | iv[12] ct tag[16] | 00 00 99 66
//! `len` counts iv + ct + tag. The ciphertext is AES-128-GCM with the 14 header bytes
//! after the prefix as associated data. Device frames start their plaintext with a
//! 4-byte return code; control/status JSON also carries a "3.5" + 12 x 0 header.
//!
//! A connection first agrees on a session key (commands 3/4/5, encrypted with the
//! device's `local_key`); everything after that uses the session key.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes128Gcm, KeyInit, Nonce};
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PORT: u16 = 6668;
/// Devices broadcast their id, IP and protocol version here every few seconds.
pub const DISCOVERY_PORT: u16 = 6667;

const PREFIX: [u8; 4] = [0, 0, 0x66, 0x99];
const SUFFIX: [u8; 4] = [0, 0, 0x99, 0x66];
const HEADER_LEN: usize = 18;
/// md5("yGAdlopoPVldABfn"): the fixed key of the UDP discovery broadcasts.
const UDP_KEY: [u8; 16] = [108, 30, 200, 226, 187, 155, 181, 154, 181, 11, 13, 175, 100, 155, 65, 10];
const VERSION_HEADER: &[u8; 15] = b"3.5\0\0\0\0\0\0\0\0\0\0\0\0";
const MAX_LEN: usize = 64 * 1024;

pub const NEG_START: u32 = 3;
pub const NEG_RESP: u32 = 4;
pub const NEG_FINISH: u32 = 5;
#[allow(dead_code)] // pushed by devices; matched by data, not by command
pub const STATUS: u32 = 8;
pub const HEART_BEAT: u32 = 9;
pub const CONTROL_NEW: u32 = 0x0d;
pub const DP_QUERY_NEW: u32 = 0x10;

pub type Key = [u8; 16];

pub struct Frame {
    pub cmd: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    /// The JSON body (after the return code and version header), if there is one.
    pub fn json(&self) -> Option<Value> {
        let start = self.payload.iter().position(|&b| b == b'{')?;
        serde_json::from_slice(&self.payload[start..]).ok()
    }

    /// Data points in a status push (`{"data":{"dps":…}}`) or query reply (`{"dps":…}`).
    pub fn dps(&self) -> Option<serde_json::Map<String, Value>> {
        let v = self.json()?;
        let dps = v.get("dps").or_else(|| v.get("data").and_then(|d| d.get("dps")))?;
        dps.as_object().cloned()
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn encode(key: &Key, seq: u32, cmd: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 12 + payload.len() + 16 + 4);
    out.extend_from_slice(&PREFIX);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&cmd.to_be_bytes());
    out.extend_from_slice(&((12 + payload.len() + 16) as u32).to_be_bytes());
    // GCM needs a fresh nonce for every message under the same key.
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).expect("no OS randomness");
    let ct = Aes128Gcm::new(key.into())
        .encrypt(Nonce::from_slice(&iv), Payload { msg: payload, aad: &out[4..HEADER_LEN] })
        .expect("AES-GCM encrypt");
    out.extend_from_slice(&iv);
    out.extend_from_slice(&ct); // ciphertext + tag
    out.extend_from_slice(&SUFFIX);
    out
}

/// One frame from the front of `buf`: Ok(None) if more bytes are needed, else the
/// frame and how many bytes it used. Garbage before a prefix is skipped.
fn decode(buf: &[u8], key: &Key) -> io::Result<Option<(Frame, usize)>> {
    let Some(start) = buf.windows(4).position(|w| w == PREFIX) else {
        return Ok(None);
    };
    let buf = &buf[start..];
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }
    let cmd = u32::from_be_bytes(buf[10..14].try_into().unwrap());
    let len = u32::from_be_bytes(buf[14..18].try_into().unwrap()) as usize;
    if !(28..=MAX_LEN).contains(&len) {
        return Err(invalid("bad frame length"));
    }
    let total = HEADER_LEN + len + 4;
    if buf.len() < total {
        return Ok(None);
    }
    let iv = &buf[HEADER_LEN..HEADER_LEN + 12];
    let body = &buf[HEADER_LEN + 12..HEADER_LEN + len];
    let mut plain = Aes128Gcm::new(key.into())
        .decrypt(Nonce::from_slice(iv), Payload { msg: body, aad: &buf[4..HEADER_LEN] })
        .map_err(|_| invalid("cannot decrypt (wrong local key?)"))?;
    // Device frames start with a 4-byte return code.
    plain.drain(..plain.len().min(4));
    if plain.starts_with(b"3.5") && plain.len() >= VERSION_HEADER.len() {
        plain.drain(..VERSION_HEADER.len());
    }
    Ok(Some((Frame { cmd, payload: plain }, start + total)))
}

fn hmac(key: &Key, data: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    m.update(data);
    m.finalize().into_bytes().into()
}

/// Parse a discovery broadcast: (device id, IP, protocol version).
pub fn parse_discovery(packet: &[u8]) -> Option<(String, String, String)> {
    let (frame, _) = decode(packet, &UDP_KEY).ok()??;
    let v = frame.json()?;
    Some((v["gwId"].as_str()?.into(), v["ip"].as_str()?.into(), v["version"].as_str().unwrap_or("").into()))
}

/// Turn a 16-character local key into bytes.
pub fn key_from_str(s: &str) -> Option<Key> {
    s.as_bytes().try_into().ok()
}

/// The sending half of a connection (cheap to share between threads).
pub struct Sender {
    stream: TcpStream,
    key: Key,
    seq: AtomicU32,
    id: String,
}

impl Sender {
    fn send(&self, cmd: u32, payload: &[u8]) -> io::Result<()> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        (&self.stream).write_all(&encode(&self.key, seq, cmd, payload))
    }

    /// Ask for every data point; the reply comes as a DP_QUERY_NEW frame.
    pub fn query(&self) -> io::Result<()> {
        self.send(DP_QUERY_NEW, b"{}")
    }

    /// Set data points, e.g. `{"1": true}`. The device answers with a STATUS push.
    pub fn set(&self, dps: Value) -> io::Result<()> {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let body = serde_json::json!({ "protocol": 5, "t": t, "data": { "dps": dps } });
        let mut payload = VERSION_HEADER.to_vec();
        payload.extend_from_slice(body.to_string().as_bytes());
        self.send(CONTROL_NEW, &payload)
    }

    pub fn heartbeat(&self) -> io::Result<()> {
        let body = serde_json::json!({ "gwId": self.id, "devId": self.id });
        self.send(HEART_BEAT, body.to_string().as_bytes())
    }

    /// Close the connection; the reader's next `recv` fails.
    pub fn close(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// The receiving half.
pub struct Receiver {
    stream: TcpStream,
    key: Key,
    buf: Vec<u8>,
}

impl Receiver {
    pub fn recv(&mut self) -> io::Result<Frame> {
        loop {
            if let Some((frame, used)) = decode(&self.buf, &self.key)? {
                self.buf.drain(..used);
                return Ok(frame);
            }
            if self.buf.len() > 2 * MAX_LEN {
                return Err(invalid("no frame in stream"));
            }
            let mut tmp = [0u8; 2048];
            let n = self.stream.read(&mut tmp)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "device closed the connection"));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }

    /// How long `recv` may block before failing (None = forever).
    pub fn set_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(t)
    }
}

/// Connect and agree on a session key.
pub fn connect(ip: IpAddr, id: &str, local_key: &Key) -> io::Result<(Sender, Receiver)> {
    let stream = TcpStream::connect_timeout(&SocketAddr::new(ip, PORT), Duration::from_secs(4))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut rx = Receiver { stream: stream.try_clone()?, key: *local_key, buf: Vec::new() };

    let mut local_nonce = [0u8; 16];
    getrandom::fill(&mut local_nonce).expect("no OS randomness");
    (&stream).write_all(&encode(local_key, 1, NEG_START, &local_nonce))?;

    let resp = loop {
        let f = rx.recv()?;
        if f.cmd == NEG_RESP {
            break f;
        }
    };
    if resp.payload.len() < 48 {
        return Err(invalid("short session key reply"));
    }
    let remote_nonce: [u8; 16] = resp.payload[..16].try_into().unwrap();
    if resp.payload[16..48] != hmac(local_key, &local_nonce) {
        return Err(invalid("device did not prove the local key"));
    }
    (&stream).write_all(&encode(local_key, 2, NEG_FINISH, &hmac(local_key, &remote_nonce)))?;

    // Session key: the XOR of both nonces, AES-GCM encrypted with the local key
    // (nonce = first 12 bytes of ours); the first 16 ciphertext bytes.
    let xor: Vec<u8> = local_nonce.iter().zip(&remote_nonce).map(|(a, b)| a ^ b).collect();
    let ct = Aes128Gcm::new(local_key.into())
        .encrypt(Nonce::from_slice(&local_nonce[..12]), xor.as_slice())
        .expect("AES-GCM encrypt");
    let session: Key = ct[..16].try_into().unwrap();

    rx.key = session;
    let tx = Sender { stream, key: session, seq: AtomicU32::new(3), id: id.to_string() };
    Ok((tx, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trip() {
        let key: Key = *b"0123456789abcdef";
        // A device frame: return code + version header + JSON.
        let mut plain = vec![0, 0, 0, 0];
        plain.extend_from_slice(VERSION_HEADER);
        plain.extend_from_slice(br#"{"protocol":4,"t":1,"data":{"dps":{"1":true}}}"#);
        let mut wire = vec![0xaa, 0xbb]; // garbage before the frame is skipped
        wire.extend(encode(&key, 7, STATUS, &plain));
        let (f, used) = decode(&wire, &key).unwrap().unwrap();
        assert_eq!(used, wire.len());
        assert_eq!(f.cmd, STATUS);
        assert_eq!(f.dps().unwrap()["1"], Value::Bool(true));
        // Incomplete frame: wait for more.
        assert!(decode(&wire[..wire.len() - 1], &key).unwrap().is_none());
        // Wrong key: error.
        assert!(decode(&wire, b"fedcba9876543210").is_err());
    }

    #[test]
    fn discovery_broadcast() {
        // Synthetic packet with an example switch ID and IP address.
        let hex = include_str!("testdata/discovery.hex").trim();
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let (id, ip, version) = parse_discovery(&bytes).unwrap();
        assert_eq!(id, "example-switch");
        assert_eq!(ip, "192.0.2.10");
        assert_eq!(version, "3.5");
    }
}
