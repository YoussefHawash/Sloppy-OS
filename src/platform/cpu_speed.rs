//! CPU speed by screen state, through the e7870-cpufreq kernel module
//! (deploy/exynos7870-cpufreq). The bootloader leaves the CPU at 902 MHz and the
//! kernel has no cpufreq; the module switches levels with Samsung's clock and
//! voltage tables. Full speed while the screen is on, a low-voltage level while
//! it is off. Without the module this does nothing.
//!
//! DECK_CPU_ON / DECK_CPU_OFF override the levels (kHz; 0 leaves the speed alone).

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

const PARAM: &str = "/sys/module/e7870_cpufreq/parameters/khz";
const ON_KHZ: u32 = 1_586_000;
const OFF_KHZ: u32 = 546_000;

fn level(var: &str, default: u32) -> u32 {
    std::env::var(var).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// The screen turned on (or the app started) / off.
pub fn screen(on: bool) {
    let khz = if on { level("DECK_CPU_ON", ON_KHZ) } else { level("DECK_CPU_OFF", OFF_KHZ) };
    if khz == 0 || !std::path::Path::new(PARAM).exists() {
        return;
    }
    static WORKER: OnceLock<Sender<u32>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = channel::<u32>();
        // A switch takes a few ms (voltage ramp, PLL relock), so it happens off the
        // UI thread; when the screen flips quickly only the last request counts.
        std::thread::Builder::new()
            .name("cpu-speed".into())
            .spawn(move || {
                while let Ok(mut khz) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        khz = newer;
                    }
                    match std::fs::write(PARAM, format!("{khz}\n")) {
                        Ok(()) => eprintln!("cpu: {} MHz", khz / 1000),
                        Err(e) => eprintln!("cpu: setting {khz} kHz: {e}"),
                    }
                }
            })
            .expect("spawn cpu-speed thread");
        tx
    });
    let _ = tx.send(khz);
}
