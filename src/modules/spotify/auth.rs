//! One-time login, run on a computer with a browser (not on the tablet).
//!
//! Uses the Authorization Code + PKCE flow, so no client secret is needed.
//! Spotify only accepts loopback IP redirects (`127.0.0.1`), so the redirect
//! must land on the machine running this command.

use super::api::{self as spotify, Config, REDIRECT_URI, SCOPES, TokenResponse, url_encode};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;

fn random_string(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("no OS randomness");
    bytes.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

pub fn run(client_id: &str, out: &Path) -> Result<(), String> {
    let verifier = random_string(96);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_string(24);
    let url = format!(
        "https://accounts.spotify.com/authorize?response_type=code&client_id={}&scope={}&redirect_uri={}\
         &code_challenge_method=S256&code_challenge={}&state={}",
        url_encode(client_id),
        url_encode(SCOPES),
        url_encode(REDIRECT_URI),
        challenge,
        state
    );

    let listener = TcpListener::bind("127.0.0.1:8888").map_err(|e| format!("cannot listen on 127.0.0.1:8888: {e}"))?;
    println!("Opening your browser to log in to Spotify. If it doesn't open, visit:\n\n{url}\n");
    let _ = std::process::Command::new("xdg-open")
        .arg(&url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();

    let code = loop {
        let (mut stream, _) = listener.accept().map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).map_err(|e| e.to_string())?;
        // "GET /callback?code=...&state=... HTTP/1.1"
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let Some(query) = target.strip_prefix("/callback?") else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        };
        let reply = |stream: &mut std::net::TcpStream, msg: &str| {
            let body = format!("<html><body style='font-family:sans-serif;padding:3em'><h2>{msg}</h2></body></html>");
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        };
        if query_param(query, "state").as_deref() != Some(state.as_str()) {
            reply(&mut stream, "State mismatch, please try again.");
            return Err("state mismatch in callback".into());
        }
        if let Some(err) = query_param(query, "error") {
            reply(&mut stream, &format!("Login failed: {err}"));
            return Err(format!("Spotify returned error: {err}"));
        }
        match query_param(query, "code") {
            Some(code) => {
                reply(&mut stream, "Spotify Deck is logged in. You can close this tab.");
                break code;
            }
            None => reply(&mut stream, "No code in callback."),
        }
    };

    let mut resp = spotify::agent()
        .post("https://accounts.spotify.com/api/token")
        .send_form([
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", client_id),
            ("code_verifier", verifier.as_str()),
        ])
        .map_err(|e| format!("token exchange: {e}"))?;
    if !resp.status().is_success() {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(format!("token exchange failed ({}): {body}", resp.status()));
    }
    let t: TokenResponse = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    let refresh_token = t.refresh_token.ok_or("Spotify did not return a refresh token")?;
    Config { client_id: client_id.to_string(), refresh_token }
        .save_to(out)
        .map_err(|e| format!("saving {}: {e}", out.display()))?;
    println!("Saved login to {}", out.display());
    Ok(())
}
