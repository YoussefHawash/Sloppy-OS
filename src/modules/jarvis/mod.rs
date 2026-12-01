//! Offline, tap-to-talk tablet commands and a timer that outlives the page.

mod command;
mod voice;

use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, JarvisPhase, JarvisState};
use command::Action;
use slint::{ComponentHandle, Timer, TimerMode, Weak};
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) const MICROPHONE: &str = "M12 14a3 3 0 0 0 3-3V5a3 3 0 0 0-6 0v6a3 3 0 0 0 3 3zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.92V21h2v-3.08A7 7 0 0 0 19 11z";

pub(super) struct Jarvis {
    ui: Weak<AppWindow>,
    deadline: Cell<Option<Instant>>,
    timer: Timer,
    recording: RefCell<Option<Arc<AtomicBool>>>,
}

pub(super) fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Rc<Jarvis> {
    let jarvis = Rc::new(Jarvis {
        ui: ui.as_weak(),
        deadline: Cell::new(None),
        timer: Timer::default(),
        recording: RefCell::new(None),
    });
    let state = ui.global::<JarvisState>();
    state.set_microphone(MICROPHONE.into());
    let controller = jarvis.clone();
    state.on_mic(move || controller.mic());

    let controller = jarvis.clone();
    let screen_for_timer = screen.clone();
    state.on_quick_action(move |phrase| {
        if let Some(ui) = controller.ui.upgrade()
            && let Some(action) = command::parse(phrase.as_str())
        {
            controller.cancel_voice();
            controller.apply(&ui, &screen_for_timer, action, false);
        }
    });

    let controller = Rc::downgrade(&jarvis);
    screen.on_change(move |on| {
        if !on && let Some(controller) = controller.upgrade() {
            controller.cancel_voice();
        }
    });

    let controller = jarvis.clone();
    let screen = screen.clone();
    state.on_finished(move |failed, transcript| {
        let Some(recording) = controller.recording.take() else {
            return;
        };
        let Some(ui) = controller.ui.upgrade() else {
            return;
        };
        let state = ui.global::<JarvisState>();
        state.set_phase(JarvisPhase::Ready);
        if recording.load(Ordering::Relaxed) {
            return;
        }
        if failed {
            state.set_response(transcript);
        } else if transcript.is_empty() {
            state.set_response("I didn’t hear a command. Tap the mic to try again.".into());
        } else {
            state.set_transcript(transcript.clone());
            if let Some(action) = command::parse(transcript.as_str()) {
                controller.apply(&ui, &screen, action, true);
            } else {
                state.set_response("Try one of the commands in Quick controls.".into());
            }
        }
    });
    jarvis
}

impl Jarvis {
    fn mic(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.recording.borrow().is_some() {
            self.cancel_voice();
            return;
        }
        let state = ui.global::<JarvisState>();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.recording.replace(Some(cancelled.clone()));
        state.set_transcript("".into());
        state.set_response("".into());
        state.set_phase(JarvisPhase::Starting);

        let weak = self.ui.clone();
        std::thread::spawn(move || {
            let progress = weak.clone();
            let active = cancelled.clone();
            let result = voice::recognize(&cancelled, move |phase| {
                let active = active.clone();
                let _ = progress.upgrade_in_event_loop(move |ui| {
                    if !active.load(Ordering::Relaxed) {
                        ui.global::<JarvisState>().set_phase(phase);
                    }
                });
            });
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.global::<JarvisState>()
                    .invoke_finished(result.is_err(), result.unwrap_or_else(|err| err).into());
            });
        });
    }

    pub(super) fn cancel_voice(&self) {
        let recording = self.recording.borrow();
        let Some(recording) = recording.as_ref() else {
            return;
        };
        recording.store(true, Ordering::Relaxed);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<JarvisState>().set_phase(JarvisPhase::Stopping);
        }
    }

    fn apply(
        self: &Rc<Self>,
        ui: &AppWindow,
        screen: &Rc<ScreenPower>,
        action: Action,
        spoken: bool,
    ) {
        let state = ui.global::<JarvisState>();
        let app = ui.global::<AppState>();
        let response = match action {
            Action::Timer(seconds) => {
                self.deadline
                    .set(Some(Instant::now() + Duration::from_secs(seconds)));
                state.set_timer_done(false);
                state.set_timer_running(true);
                state.set_countdown(countdown(seconds).into());
                let controller = Rc::downgrade(self);
                let screen = screen.clone();
                self.timer
                    .start(TimerMode::Repeated, Duration::from_secs(1), move || {
                        if let Some(controller) = controller.upgrade() {
                            controller.tick(&screen);
                        }
                    });
                "Timer started.".to_string()
            }
            Action::CancelTimer => {
                if self.deadline.take().is_some() {
                    self.timer.stop();
                    state.set_timer_running(false);
                    state.set_countdown("00:00".into());
                    "Timer cancelled.".into()
                } else {
                    "There’s no active timer.".into()
                }
            }
            Action::Brightness(_) | Action::AdjustBrightness(_) => {
                let percent = match action {
                    Action::Brightness(percent) => percent,
                    Action::AdjustBrightness(delta) => {
                        (app.get_brightness() * 100.0).round() as i32 + delta
                    }
                    _ => unreachable!(),
                };
                app.invoke_set_brightness(percent as f32 / 100.0);
                format!(
                    "Brightness is {} percent.",
                    (app.get_brightness() * 100.0).round() as i32
                )
            }
            Action::Open(page) => {
                app.invoke_open(page.into());
                let name = match page {
                    "spotify" => "Spotify",
                    "settings" => "Settings",
                    _ => "Home",
                };
                format!("Opening {name}.")
            }
            Action::Notes => {
                self.open_notes(ui);
                "Opening your notes.".into()
            }
        };
        if spoken {
            voice::speak(&response);
        }
        state.set_response(response.into());
    }

    fn open_notes(&self, ui: &AppWindow) {
        let state = ui.global::<JarvisState>();
        if state.get_notes_open() {
            return;
        }
        state.set_notes_open(true);
        if state.get_notes_loading() {
            return;
        }
        state.set_notes_loading(true);
        state.set_notes("Loading notes…".into());
        let weak = self.ui.clone();
        std::thread::spawn(move || {
            let path = crate::settings::config_dir().join("jarvis-notes.txt");
            let mut bytes = Vec::new();
            let text = match std::fs::File::open(&path)
                .and_then(|file| file.take(16_385).read_to_end(&mut bytes))
            {
                Ok(0) => "Your notes file is empty.".into(),
                Ok(_) => {
                    let truncated = bytes.len() > 16_384;
                    bytes.truncate(16_384);
                    let mut text = String::from_utf8_lossy(&bytes).into_owned();
                    if truncated {
                        text.push_str("\n\nShowing the first 16 KB.");
                    }
                    text
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    "Add a plain-text file at ~/.config/assistant/jarvis-notes.txt.".into()
                }
                Err(err) => {
                    eprintln!("jarvis: cannot read notes: {err}");
                    "Could not read your notes.".into()
                }
            };
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let state = ui.global::<JarvisState>();
                state.set_notes(text.into());
                state.set_notes_loading(false);
            });
        });
    }

    fn tick(&self, screen: &ScreenPower) {
        let Some(ui) = self.ui.upgrade() else {
            self.timer.stop();
            return;
        };
        let Some(deadline) = self.deadline.get() else {
            return;
        };
        let left = deadline.saturating_duration_since(Instant::now());
        let state = ui.global::<JarvisState>();
        state.set_countdown(countdown(left.as_secs() + u64::from(left.subsec_nanos() > 0)).into());
        if left.is_zero() {
            self.deadline.set(None);
            self.timer.stop();
            state.set_timer_running(false);
            state.set_timer_done(true);
            screen.set_on(true);
            voice::speak("Time is up.");
        }
    }
}

fn countdown(seconds: u64) -> String {
    let minutes = (seconds / 60) % 60;
    let hours = seconds / 3600;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}
