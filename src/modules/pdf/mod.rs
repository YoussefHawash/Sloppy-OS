//! A single unprivileged MuPDF worker owns the document. Only the current
//! image crosses onto Slint's UI thread. Drawing previews are local.
use crate::{AppState, AppWindow, PdfHit, PdfMark, PdfState};
use serde::Deserialize;
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, SharedString};
use std::cell::RefCell;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;

#[derive(Deserialize)]
struct Mark {
    tool: String,
    points: Vec<[f32; 2]>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Reply {
    error: String,
    library: bool,
    files: Vec<String>,
    title: String,
    width: u32,
    height: u32,
    page: i32,
    count: i32,
    bookmarks: Vec<i32>,
    note: String,
    marks: Vec<Mark>,
    query: String,
    hits: Vec<[f32; 4]>,
    undo: bool,
    message: String,
    #[serde(skip)]
    rgb: Vec<u8>,
}

struct Worker(Child, BufReader<ChildStdout>);

impl Worker {
    fn start() -> io::Result<Self> {
        let mut child = Command::new("python3")
            .args(["-I", "-c", include_str!("worker.py")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(Self(child, output))
    }

    fn request(&mut self, job: &Value) -> io::Result<Reply> {
        writeln!(self.0.stdin.as_mut().unwrap(), "{job}")?;
        let mut header = String::new();
        self.1.read_line(&mut header)?;
        let mut reply: Reply = serde_json::from_str(&header)?;
        if reply.width > 2101 || reply.height > 3101 {
            return Err(io::Error::other("PDF image exceeds render limits"));
        }
        reply
            .rgb
            .resize((reply.width * reply.height * 3) as usize, 0);
        self.1.read_exact(&mut reply.rgb)?;
        Ok(reply)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn path(points: &[[f32; 2]]) -> SharedString {
    let mut out = String::new();
    for (i, [x, y]) in points.iter().enumerate() {
        let cmd = if i == 0 { 'M' } else { 'L' };
        let _ = write!(out, "{cmd}{:.1} {:.1}", x * 1000., y * 1000.);
    }
    out.into()
}

fn show(ui: &AppWindow, reply: Reply) {
    let state = ui.global::<PdfState>();
    state.set_busy(false);
    state.set_preview("".into());
    if !reply.error.is_empty() {
        state.set_message(reply.error.into());
        return;
    }
    state.set_message(reply.message.into());
    state.set_library(reply.library);
    if reply.library {
        state.set_picture(Default::default());
        state.set_files(ModelRc::from(
            reply
                .files
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>()
                .as_slice(),
        ));
        return;
    }
    if !reply.rgb.is_empty() {
        state.set_picture(slint::Image::from_rgb8(slint::SharedPixelBuffer::<
            slint::Rgb8Pixel,
        >::clone_from_slice(
            &reply.rgb,
            reply.width,
            reply.height,
        )));
        state.set_ratio(reply.width as f32 / reply.height as f32);
        state.set_revision(state.get_revision().wrapping_add(1));
    }
    state.set_title(reply.title.into());
    state.set_page(reply.page);
    state.set_count(reply.count);
    state.set_bookmarked(reply.bookmarks.contains(&reply.page));
    state.set_bookmarks(ModelRc::from(reply.bookmarks.as_slice()));
    state.set_note(reply.note.into());
    state.set_query(reply.query.into());
    state.set_can_undo(reply.undo);
    let marks: Vec<_> = reply
        .marks
        .iter()
        .map(|m| PdfMark {
            line: path(&m.points),
            highlight: m.tool == "highlight",
        })
        .collect();
    state.set_marks(ModelRc::from(marks.as_slice()));
    let hits: Vec<_> = reply
        .hits
        .into_iter()
        .map(|[left, top, w, h]| PdfHit { left, top, w, h })
        .collect();
    state.set_hits(ModelRc::from(hits.as_slice()));
}

pub fn init(ui: &AppWindow) {
    let (tx, rx) = mpsc::channel::<Value>();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut worker = None;
        for job in rx {
            if job.is_null() {
                worker = None;
                continue;
            }
            let result = (|| {
                if worker.is_none() {
                    worker = Some(Worker::start()?);
                }
                worker.as_mut().unwrap().request(&job)
            })();
            let reply = result.unwrap_or_else(|e| {
                worker = None;
                eprintln!("PDF worker: {e}");
                Reply {
                    error: "PDF engine unavailable. Refresh the library or check python3-pymupdf."
                        .into(),
                    ..Default::default()
                }
            });
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if ui.global::<AppState>().get_current() == "pdf" {
                    show(&ui, reply);
                }
            });
        }
    });
    let state = ui.global::<PdfState>();
    let weak = ui.as_weak();
    let close = tx.clone();
    let window = ui.as_weak();
    state.on_close(move || {
        if let Some(ui) = window.upgrade() {
            let state = ui.global::<PdfState>();
            state.set_picture(Default::default());
            state.set_library(true);
            state.set_marks(Default::default());
            state.set_preview("".into());
            state.set_busy(false);
        }
        let _ = close.send(Value::Null);
    });
    let actions = tx.clone();
    state.on_pop(|s| {
        let mut v = s.to_string();
        v.pop();
        v.into()
    });
    state.on_action(move |op, arg| {
        let Some(ui) = weak.upgrade() else { return };
        let pdf = ui.global::<PdfState>();
        if pdf.get_busy() && op != "library" {
            return;
        }
        pdf.set_busy(true);
        pdf.set_message("".into());
        let _ = actions.send(json!({"op":op.as_str(),"arg":arg.as_str()}));
    });
    let weak = ui.as_weak();
    let points = RefCell::new(Vec::new());
    state.on_draw(move |event, tool, x, y| {
        let Some(ui) = weak.upgrade() else { return };
        let pdf = ui.global::<PdfState>();
        let mut line = points.borrow_mut();
        if event == "start" {
            line.clear();
        }
        if pdf.get_busy() || event == "cancel" {
            line.clear();
            pdf.set_preview("".into());
            return;
        }
        let p = [x.clamp(0., 1.), y.clamp(0., 1.)];
        if event != "start" && line.is_empty() {
            return;
        }
        if line.last() != Some(&p) {
            line.push(p);
        }
        if tool != "erase" {
            pdf.set_preview(path(&line));
        }
        if event == "end" {
            pdf.set_busy(true);
            let _ = tx.send(json!({"op":tool.as_str(),"points":*line}));
            line.clear();
        }
    });
}
