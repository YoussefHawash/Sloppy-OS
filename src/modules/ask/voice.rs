//! Records one spoken request with the tablet's microphone. Nothing listens before the
//! microphone button is tapped and nothing is written to disk.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const RATE: usize = 16000;
/// 100 ms of 16-bit samples.
const CHUNK: usize = RATE / 10 * 2;
const LONGEST: usize = 250;
/// Done after this much silence following speech …
const PAUSE: usize = 13;
/// … or this much without any.
const NOTHING: usize = 70;

/// Decides from the loudness of each 100 ms when somebody has finished speaking.
#[derive(Default)]
struct Ear {
    floor: Option<f32>,
    chunks: usize,
    loud: usize,
    quiet: usize,
}

impl Ear {
    /// True when the request is complete.
    fn hear(&mut self, rms: f32) -> bool {
        self.chunks += 1;
        // The first 200 ms are the microphone settling.
        if self.chunks <= 2 {
            return false;
        }
        let floor = self.floor.map_or(rms, |f| if rms < f { rms } else { f + (rms - f) * 0.01 }).max(1.0);
        self.floor = Some(floor);
        if rms > floor * 2.5 + 8.0 {
            self.loud += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        self.chunks >= LONGEST || if self.loud >= 3 { self.quiet >= PAUSE } else { self.chunks >= NOTHING }
    }
}

/// Loudness without the microphone's DC offset.
fn rms(pcm: &[u8]) -> f32 {
    let s: Vec<f32> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32).collect();
    let mean = s.iter().sum::<f32>() / s.len().max(1) as f32;
    (s.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

/// Record until the speaker pauses or `stop` is set. 16 kHz mono s16le.
pub fn record(stop: Arc<AtomicBool>, level: impl Fn(f32)) -> Result<Vec<u8>, String> {
    let mut arecord = Command::new("arecord")
        .args(["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("The microphone can't be used: {e}"))?;
    let mut out = arecord.stdout.take().unwrap();
    let (mut sound, mut chunk, mut ear) = (Vec::new(), [0u8; CHUNK], Ear::default());
    while !stop.load(Ordering::Relaxed) && out.read_exact(&mut chunk).is_ok() {
        sound.extend_from_slice(&chunk);
        let loud = rms(&chunk);
        level(((loud.max(1.0).log10() - 1.0) / 2.5).clamp(0.0, 1.0));
        if ear.hear(loud) {
            break;
        }
    }
    let _ = arecord.kill();
    let mut said = String::new();
    if let Some(mut e) = arecord.stderr.take() {
        let _ = e.read_to_string(&mut said);
    }
    let _ = arecord.wait();
    if sound.is_empty() && !stop.load(Ordering::Relaxed) {
        return Err(format!("The microphone gave no sound. {}", said.lines().last().unwrap_or("")).trim().into());
    }
    Ok(sound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn length(levels: impl Iterator<Item = f32>) -> usize {
        let mut ear = Ear::default();
        levels.take_while(|l| !ear.hear(*l)).count() + 1
    }

    #[test]
    fn stops_after_a_pause_in_speech() {
        let speech = std::iter::repeat_n(20.0, 10).chain(std::iter::repeat_n(400.0, 15)).chain(std::iter::repeat(22.0));
        assert_eq!(length(speech), 10 + 15 + PAUSE);
    }

    #[test]
    fn gives_up_on_silence_and_never_runs_on() {
        assert_eq!(length(std::iter::repeat(20.0)), NOTHING);
        assert_eq!(length((0..).map(|i| if i % 8 == 0 { 20.0 } else { 500.0 })), LONGEST);
    }

    #[test]
    fn loudness_ignores_the_offset() {
        let pcm: Vec<u8> = (0..1600).flat_map(|_| 5000i16.to_le_bytes()).collect();
        assert!(rms(&pcm) < 1.0);
    }
}
