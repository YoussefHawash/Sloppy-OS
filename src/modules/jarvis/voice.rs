use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::JarvisPhase;

pub(super) fn recognize(
    cancelled: &AtomicBool,
    phase: impl Fn(JarvisPhase) + Send,
) -> Result<String, String> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("Voice capture cancelled.".into());
    }
    if !std::path::Path::new("/dev/snd").is_dir() {
        return Err("No audio devices detected. Connect an ALSA microphone to use voice.".into());
    }

    let dir = crate::settings::config_dir().join("jarvis");
    let mut child = Command::new(dir.join("venv/bin/python"))
        .args(["-c", include_str!("recognize.py")])
        .arg(dir.join("model"))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            eprintln!("jarvis: cannot start speech recognition: {err}");
            "Set up offline speech recognition to enable the microphone.".to_string()
        })?;

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    std::thread::scope(|scope| {
        let output = scope.spawn(move || -> Option<String> {
            let mut lines = BufReader::new(stdout).take(4096).lines();
            if lines.next()?.ok()? != "listening" {
                return None;
            }
            phase(JarvisPhase::Listening);
            if lines.next()?.ok()? != "recognizing" {
                return None;
            }
            phase(JarvisPhase::Recognizing);
            lines.next()?.ok()
        });
        let diagnostics = scope.spawn(move || {
            let mut message = String::new();
            let _ = stderr.take(8192).read_to_string(&mut message);
            message
        });
        loop {
            // The recorder runs as a descendant of the Python helper.
            if cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline {
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return Err("Voice capture timed out. Try again.".into());
            }
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    return output
                        .join()
                        .ok()
                        .flatten()
                        .ok_or_else(|| "Speech recognition returned no result.".into());
                }
                Ok(Some(_)) => {
                    let diagnostics = diagnostics.join().unwrap_or_default();
                    eprintln!("jarvis: speech recognition failed: {}", diagnostics.trim());
                    return Err(match diagnostics.lines().last().and_then(|message| message.strip_prefix("Jarvis: ")) {
                        Some(message) => message.into(),
                        _ => "Speech recognition failed. Check the audio device and speech model."
                            .into(),
                    });
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                Err(err) => {
                    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                    let _ = child.wait();
                    eprintln!("jarvis: waiting for speech recognition: {err}");
                    return Err("Could not finish voice capture.".into());
                }
            }
        }
    })
}

pub(super) fn speak(text: &str) {
    if std::path::Path::new("/dev/snd").is_dir() {
        let text = text.to_owned();
        std::thread::spawn(move || {
            if let Err(err) = Command::new("espeak-ng")
                .arg(text)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                && err.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("jarvis: speech playback: {err}");
            }
        });
    }
}
