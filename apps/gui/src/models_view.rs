//! The AI models on first open. They are not in the app's zip: when any is missing a dialog
//! offers to download them (`fetch`), shows the progress and can stop; Find the camera, Find
//! players and making a clip open it again until they are in place. Pictures, drawing and
//! saving work without them.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use football_notes_api::fetch::{self, ModelFile};
use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, Kit};

use crate::state::{Done, Gui};
use crate::theme::*;

/// Where the models are, which are missing, and the dialog and download about them.
pub struct Models {
    pub dir: PathBuf,
    pub missing: Vec<ModelFile>,
    pub dialog: bool,
    pub job: Option<Job>,
    pub error: Option<String>,
}

impl Models {
    pub fn new(dir: PathBuf) -> Models {
        let missing = fetch::missing(&dir);
        Models { dir, missing, dialog: false, job: None, error: None }
    }
}

/// A download running in the background.
pub struct Job {
    pub done: u64,
    pub total: u64,
    pub stop: Arc<AtomicBool>,
}

/// From the download thread.
pub enum Event {
    Progress { done: u64, total: u64 },
    Finished(Result<(), String>),
}

/// When the app opens: the dialog, if any model is missing.
pub fn on_start(g: &mut Gui) {
    g.models.dialog = !g.models.missing.is_empty();
}

/// True, with the dialog open, when the models aren't all in place (looked at again, in case
/// they were copied in by hand).
pub fn ask_if_missing(g: &mut Gui) -> bool {
    g.models.missing = fetch::missing(&g.models.dir);
    if g.models.missing.is_empty() {
        return false;
    }
    g.models.dialog = true;
    true
}

/// Downloads what is missing, in the background.
fn start(g: &mut Gui) {
    if g.models.job.is_some() {
        return;
    }
    g.models.missing = fetch::missing(&g.models.dir);
    let (dir, files) = (g.models.dir.clone(), g.models.missing.clone());
    let stop = Arc::new(AtomicBool::new(false));
    g.models.error = None;
    g.models.job = Some(Job { done: 0, total: fetch::bytes(&files), stop: stop.clone() });
    let sink = g.worker.sink();
    let work = move || {
        let mut last = Instant::now() - Duration::from_secs(1);
        let result = fetch::download(&dir, &files, &mut |done, total| {
            if last.elapsed() > Duration::from_millis(200) {
                sink.send(Done::Models(Event::Progress { done, total }));
                last = Instant::now();
            }
            !stop.load(Ordering::SeqCst)
        });
        sink.send(Done::Models(Event::Finished(result)));
    };
    if g.worker.threaded() {
        std::thread::Builder::new().name("football-notes models".into()).spawn(work).expect("models thread");
    } else {
        work();
        g.drain();
    }
}

pub fn on_event(g: &mut Gui, e: Event) {
    match e {
        Event::Progress { done, total } => {
            if let Some(j) = &mut g.models.job {
                (j.done, j.total) = (done, total);
            }
        }
        Event::Finished(result) => {
            g.models.job = None;
            g.models.missing = fetch::missing(&g.models.dir);
            match result {
                Ok(()) => {
                    g.models.dialog = false;
                    g.status = "AI models downloaded: Find the camera and Find players are ready".into();
                }
                Err(e) if e == fetch::STOPPED => g.models.error = Some("Stopped. Download again to carry on: the files already finished are kept.".into()),
                Err(e) => {
                    g.models.error = Some(format!("The download didn't finish: {e}"));
                    g.models.dialog = true;
                }
            }
        }
    }
}

/// Where the models go, as a person would say it: the usual places by name, a full path only for
/// another folder (the app data one, when the app's own folder can't be written).
pub fn place(dir: &std::path::Path) -> String {
    let same = |a: &std::path::Path, b: &std::path::Path| std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(a, b)| a == b) || a == b;
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("models")));
    if beside.is_some_and(|b| same(dir, &b)) {
        "a models folder next to the app".into()
    } else if dir.is_relative() {
        format!("the {} folder", dir.display())
    } else {
        dir.display().to_string()
    }
}

/// The status line while a hidden download runs.
pub fn status(g: &Gui) -> Option<String> {
    let j = g.models.job.as_ref()?;
    Some(format!("Downloading the AI models: {} of {}…", fetch::megabytes(j.done), fetch::megabytes(j.total)))
}

pub fn dialog(g: &Gui, k: &Kit) -> Option<El> {
    let m = &g.models;
    if !m.dialog {
        return None;
    }
    let size = fetch::megabytes(fetch::bytes(&m.missing));
    let mut card = col()
        .key("models-card")
        .w(460.0)
        .padding(18.0)
        .gap(10.0)
        .radius(10.0)
        .fill(card())
        .border(1.0, border())
        .child(label("Download the AI models"))
        .child(small(format!("football-notes finds the camera and the players with three AI models. They are downloaded once, from the project's GitHub page: {size}, a few minutes on a fast connection.")).wrap())
        .child(small("Pictures, drawing and saving work without them.").wrap())
        .child(small(format!("They go in {}.", place(&m.dir))).wrap().key("models-dir"));
    if let Some(j) = &m.job {
        let fraction = if j.total > 0 { j.done as f64 / j.total as f64 } else { 0.0 };
        card = card.child(
            row()
                .key("models-progress")
                .gap(10.0)
                .center_y()
                .child(crate::clip_view::progress_bar("models-bar", fraction))
                .child(small(format!("{} of {}", fetch::megabytes(j.done), fetch::megabytes(j.total))).key("models-done")),
        );
    }
    if let Some(e) = &m.error {
        card = card.child(text(e.clone()).font(rune::TextStyle::new(12.0, 400.0)).color(warn()).wrap().key("models-error"));
    }
    let actions = row().key("models-actions").gap(6.0).justify_end();
    let actions = if m.job.is_some() {
        actions
            .child(Button::new("Hide").help("The download carries on; the status line shows how far it is.").on_press(|g: &mut Gui| g.models.dialog = false).build(k).key("models-hide"))
            .child(
                Button::new("Stop")
                    .on_press(|g: &mut Gui| {
                        if let Some(j) = &g.models.job {
                            j.stop.store(true, Ordering::SeqCst);
                        }
                    })
                    .build(k)
                    .key("models-stop"),
            )
    } else {
        actions
            .child(Button::new("Not now").help("Find the camera or Find players offers it again.").on_press(|g: &mut Gui| g.models.dialog = false).build(k).key("models-later"))
            .child(Button::new(if m.error.is_some() { "Download again" } else { "Download" }).on_press(|g: &mut Gui| start(g)).build(k).key("models-download"))
    };
    card = card.child(actions);
    Some(el().key("models-dialog").absolute(0.0, 0.0).w_full().h_full().center().fill(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.45 }).child(card.modal(true, |g: &mut Gui| g.models.dialog = false)))
}
