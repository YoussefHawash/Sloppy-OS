//! Persistent assistant settings (~/.config/assistant/settings.json).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// Screen-off choices shown in Settings, in seconds (0 = never).
pub const TIMEOUTS: [u64; 5] = [30, 60, 120, 300, 0];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    pub brightness: Option<f32>,
    #[serde(default = "default_timeout_index")]
    pub timeout_index: usize,
}

fn default_timeout_index() -> usize {
    1 // 1 minute: the backlight is the biggest battery drain
}

impl Default for Settings {
    fn default() -> Self {
        Self { brightness: None, timeout_index: default_timeout_index() }
    }
}

pub fn config_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    PathBuf::from(home).join(".config/assistant")
}

impl Settings {
    fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        if let Err(e) = std::fs::write(&path, serde_json::to_vec_pretty(self).unwrap()) {
            eprintln!("settings: cannot save {}: {e}", path.display());
        }
    }

    pub fn timeout(&self) -> Option<Duration> {
        match TIMEOUTS.get(self.timeout_index).copied().unwrap_or(60) {
            0 => None,
            s => Some(Duration::from_secs(s)),
        }
    }
}
