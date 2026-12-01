//! Landscape auto-rotation from the LIS2DS12 accelerometer (IIO sysfs).
//!
//! Only the two landscape orientations are followed: 1 (Home right) and
//! 3 (Home left). Axes as calibrated for the console autorotate script:
//! Home right x ≈ +1750, Home left x ≈ -1900 raw counts (1 g ≈ 2000).

use super::Rotation;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Raw counts the x axis must exceed (about 0.55 g), and it must dominate y.
const THRESHOLD: i32 = 1100;
/// How often the sensor is read while the screen is on.
pub const INTERVAL: Duration = Duration::from_millis(500);
/// Consecutive readings that must agree before rotating (debounce).
const AGREE: u8 = 2;
const NONE: u8 = 0xff;

/// Follows the accelerometer on a thread of its own: reading an axis blocks for
/// ~400 ms (the driver powers the sensor up and waits for a sample at its 10 Hz
/// output rate). On the UI thread that froze the app for most of every second.
pub struct AutoRotate {
    inner: Arc<Inner>,
}

struct Inner {
    /// A rotation the thread settled on that the UI hasn't applied yet (NONE: none).
    pending: AtomicU8,
    /// The sensor is only read while the screen is on.
    active: Mutex<bool>,
    wake: Condvar,
}

fn read(p: &Path) -> Option<i32> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// The landscape orientation the reading points to, if it clearly points to one.
fn orientation(x: i32, y: i32) -> Option<Rotation> {
    if x.abs() <= y.abs() {
        None
    } else if x >= THRESHOLD {
        Some(Rotation(1))
    } else if x <= -THRESHOLD {
        Some(Rotation(3))
    } else {
        None
    }
}

impl AutoRotate {
    /// Starts following the sensor from `current`; `notify` wakes the event loop
    /// when a new rotation is waiting (see `take`).
    pub fn start(current: Rotation, notify: impl Fn() + Send + 'static) -> Option<Self> {
        let dir = std::fs::read_dir("/sys/bus/iio/devices").ok()?.flatten().map(|e| e.path()).find(|d| {
            std::fs::read_to_string(d.join("name")).is_ok_and(|n| n.trim() == "lis2ds12")
        })?;
        let inner = Arc::new(Inner { pending: AtomicU8::new(NONE), active: Mutex::new(true), wake: Condvar::new() });
        let t = inner.clone();
        let (x_path, y_path): (PathBuf, PathBuf) = (dir.join("in_accel_x_raw"), dir.join("in_accel_y_raw"));
        std::thread::Builder::new()
            .name("autorotate".into())
            .spawn(move || {
                let mut reported = current;
                let (mut candidate, mut seen) = (None, 0u8);
                loop {
                    {
                        let mut active = t.active.lock().unwrap();
                        while !*active {
                            active = t.wake.wait(active).unwrap();
                        }
                    }
                    let started = Instant::now();
                    if let (Some(x), Some(y)) = (read(&x_path), read(&y_path)) {
                        match orientation(x, y) {
                            Some(r) if r != reported => {
                                if candidate == Some(r) {
                                    seen += 1;
                                } else {
                                    candidate = Some(r);
                                    seen = 1;
                                }
                                if seen >= AGREE {
                                    seen = 0;
                                    reported = r;
                                    t.pending.store(r.0, Ordering::Relaxed);
                                    notify();
                                }
                            }
                            _ => seen = 0,
                        }
                    }
                    std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
                }
            })
            .ok()?;
        Some(Self { inner })
    }

    /// Read the sensor only while the screen is on.
    pub fn set_active(&self, on: bool) {
        let mut active = self.inner.active.lock().unwrap();
        if *active != on {
            *active = on;
            self.inner.wake.notify_all();
        }
    }

    /// A new rotation to apply, if the thread found one.
    pub fn take(&self) -> Option<Rotation> {
        let v = self.inner.pending.swap(NONE, Ordering::Relaxed);
        (v != NONE).then_some(Rotation(v))
    }
}

/// Where the current rotation is published for the devtools (tap/screenshot).
pub const STATE_FILE: &str = "/tmp/assistant-rotation";

pub fn publish(r: Rotation) {
    let _ = std::fs::write(STATE_FILE, format!("{}\n", r.0));
}
