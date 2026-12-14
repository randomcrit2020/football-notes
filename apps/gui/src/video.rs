//! Picking moments from a video. While a video is open it takes the middle of the window: the
//! frame as large as fits, a timeline for the whole video, a fine timeline for the minute
//! around the current moment (a 90-minute match on one bar is several seconds a pixel), frame
//! and second steps, a "go to" box and keyboard steps. Taking a frame adds it to the open gallery
//! (the video stays open for the next one) or starts a project from it.
//!
//! Frames come from the video thread (`scrub`): steps read on through one open ffmpeg, frames
//! already seen come from memory, and only jumps start a new ffmpeg.

use rune::{El, Key, KeyEvent, SurfaceFit, Tx, col, el, row};
use rune_kit::{Button, Kit, Slider, TextInput};
use serde_json::{Value, json};

use crate::state::{Gui, Mode, Video};
use crate::theme::*;

/// The fine timeline covers this many seconds around the current moment.
pub const FINE_WINDOW: f64 = 60.0;
/// Videos longer than this get the fine timeline.
const FINE_FROM: f64 = 90.0;
/// Moves to the frame nearest `time` (seconds).
pub fn seek(g: &mut Gui, time: f64) {
    let Some(fps) = g.video.as_ref().map(|v| v.fps) else { return };
    let n = if time.is_finite() { (time.max(0.0) * fps).round() } else { f64::MAX };
    seek_frame(g, n.min(i64::MAX as f64) as i64);
}

/// Moves to frame `n` (clamped to the video) and asks the video thread for it.
pub fn seek_frame(g: &mut Gui, n: i64) {
    let Some(v) = &mut g.video else { return };
    v.index = n.clamp(0, v.scrub.frames.saturating_sub(1) as i64) as u64;
    v.time = v.index as f64 / v.fps;
    let (start, end) = fine_window(v);
    if v.time < start || v.time > end {
        recentre(v);
    }
    v.seq += 1;
    let (seq, index) = (v.seq, v.index);
    v.scrub.show(seq, index);
    if !g.worker.threaded() {
        g.drain();
    }
}

fn last_frame(v: &Video) -> f64 {
    v.scrub.frames.saturating_sub(1) as f64 / v.fps
}

/// The fine timeline's range.
pub fn fine_window(v: &Video) -> (f64, f64) {
    let len = FINE_WINDOW.min(v.duration);
    (v.window, (v.window + len).min(v.duration))
}

/// Centres the fine timeline on the current moment.
pub fn recentre(v: &mut Video) {
    let len = FINE_WINDOW.min(v.duration);
    v.window = (v.time - len / 2.0).clamp(0.0, (v.duration - len).max(0.0));
}

/// `1:02:03.5`, `47:12.5`, `2832.5` or `2832.5s` → seconds.
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches('s').trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for part in s.split(':') {
        let x: f64 = part.trim().parse().ok()?;
        if !(0.0..f64::MAX).contains(&x) {
            return None;
        }
        total = total * 60.0 + x;
    }
    Some(total)
}

/// `0:46:42.12` for long videos, `0:06.24` for short ones.
pub fn clock(t: f64, long: bool) -> String {
    let t = t.max(0.0);
    let h = (t / 3600.0).floor();
    let m = ((t - h * 3600.0) / 60.0).floor();
    let s = t - h * 3600.0 - m * 60.0;
    if long { format!("{h}:{m:02}:{s:05.2}") } else { format!("{}:{s:05.2}", h * 60.0 + m) }
}

fn step(g: &mut Gui, seconds: f64) {
    if let Some(v) = &g.video {
        let n = v.index as i64 + (seconds * v.fps).round() as i64;
        seek_frame(g, n);
    }
}

fn step_frames(g: &mut Gui, n: i64) {
    if let Some(i) = g.video.as_ref().map(|v| v.index as i64) {
        seek_frame(g, i + n);
    }
}

#[cfg(test)]
pub fn goto_for_tests(g: &mut Gui, tx: &mut Tx) {
    goto(g, tx);
}

fn goto(g: &mut Gui, _tx: &mut Tx) {
    let Some(text) = g.video.as_ref().map(|v| v.goto.text.clone()) else { return };
    match parse_time(&text) {
        Some(t) => {
            seek(g, t);
            if let Some(v) = &mut g.video {
                v.goto = rune::TextEdit::new("");
            }
        }
        None => g.error = Some(format!("“{text}” is not a time: try 47:12.5 or 1:02:03")),
    }
}

/// Takes the current moment: a new gallery picture (the video stays open), or a new project from
/// a frame saved next to the video.
pub fn take_frame(g: &mut Gui) {
    let Some(v) = &g.video else { return };
    // Rounded down to the millisecond, so grabbing it later lands on this very frame.
    let (path, time) = (v.path.clone(), football_notes_media::frame_time(v.index, v.fps));
    if g.gallery.is_some() {
        if let Some(v) = &mut g.video {
            v.taken.push(time);
            v.taken.sort_by(f64::total_cmp);
        }
        let long = g.video.as_ref().is_some_and(|v| v.duration >= 3600.0);
        g.exec(
            "add_entry",
            json!({"video": path, "time": time, "open": false}),
            Some(Box::new(move |g: &mut Gui, r: &Value| {
                g.status = format!("Picture {} added from {}: click it in the strip below to draw on it", r["position"].as_u64().map(|i| (i + 1).to_string()).unwrap_or_else(|| "?".into()), clock(time, long));
                g.request_thumbnails();
            })),
        );
        return;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "frame".into());
    let out = path.with_file_name(format!("{stem}-{time:.2}s.png"));
    match football_notes_media::grab_frame(&path, time, &out) {
        Ok(()) => {
            g.video = None;
            g.mode = Mode::Editor;
            g.exec("new_project", json!({"image": out, "discard_changes": false}), None);
        }
        Err(e) => g.error = Some(e.to_string()),
    }
}

/// Keys while a video is open. Text fields keep their own keys; these only see the rest.
pub fn on_key(g: &mut Gui, ev: &KeyEvent) -> bool {
    if !g.video_shown() {
        return false;
    }
    let m = ev.mods;
    match &ev.key {
        Key::Left | Key::Right => {
            let dir = if ev.key == Key::Left { -1.0 } else { 1.0 };
            if m.cmd || m.ctrl {
                step(g, dir * 10.0);
            } else if m.shift {
                step(g, dir);
            } else {
                step_frames(g, dir as i64);
            }
        }
        Key::Up => step(g, 60.0),
        Key::Down => step(g, -60.0),
        Key::Home => seek(g, 0.0),
        Key::End => seek(g, f64::MAX),
        Key::Enter => take_frame(g),
        Key::Escape => g.video = None,
        Key::Text(t) if t.eq_ignore_ascii_case("f") && !m.cmd && !m.alt => {
            if let Some(v) = &mut g.video {
                v.theatre = !v.theatre;
            }
        }
        _ => return false,
    }
    true
}

/// Small ticks above the whole-video timeline where moments were taken.
fn ticks(v: &Video) -> El {
    // Flex gaps proportional to the time between ticks place them along the bar without
    // knowing its width.
    let mut r = row().key("ticks").h(8.0).grow(1.0).min_w(0.0).px(9.0);
    let mut last = 0.0;
    for (i, t) in v.taken.iter().enumerate() {
        r = r.child(el().key(format!("gap-{i}")).grow((t - last).max(0.0) as f32 + 1e-3));
        r = r.child(el().key(format!("tick-{i}")).w(2.0).h(8.0).radius(1.0).fill(accent()));
        last = *t;
    }
    r.child(el().key("gap-end").grow((v.duration - last).max(0.0) as f32 + 1e-3))
}

fn timeline(key: &str, v: &Video, start: f64, end: f64, k: &Kit, on_change: impl Fn(&mut Gui, f32, bool) + 'static) -> El {
    el().key(format!("{key}-slot")).grow(1.0).min_w(0.0).child(
        Slider::new(key, v.time.clamp(start, end) as f32)
            .range(start as f32..=end.max(start + 0.01) as f32)
            .step((1.0 / v.fps) as f32)
            .fill()
            .value_text(clock(v.time, v.duration >= 3600.0))
            .on_change(on_change)
            .build(k),
    )
}

/// The video view: replaces the picture and its tools while a video is open.
pub fn view(g: &Gui, k: &Kit) -> Option<El> {
    let v = g.video.as_ref().filter(|v| !v.parked)?;
    let long = v.duration >= 3600.0;
    let frame = if v.has_frame {
        el().key("video-frame").grow(1.0).min_h(0.0).w_full().fill(stage()).pixels_fit(&v.frame, SurfaceFit::Fit)
    } else {
        el().key("video-frame").grow(1.0).min_h(0.0).w_full().fill(stage()).center().child(small("Loading the frame…"))
    };
    let name = v.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let frame_no = (v.time * v.fps).round() as u64;

    let header = row()
        .key("video-header")
        .gap(12.0)
        .center_y()
        .child(label(name).truncate().min_w(0.0).shrink())
        .child(el().grow(1.0))
        .child(rune::text(clock(v.time, long)).font(rune::TextStyle::new(20.0, 600.0)).color(text_color()).key("video-clock"))
        .child(small(format!("/ {}  ·  frame {frame_no}  ·  {:.3} fps", clock(v.duration, long), v.fps)).key("video-length"))
        .child(el().w(12.0))
        .child(small("Go to"))
        .child(TextInput::new(&v.goto).placeholder("47:12.5").on_edit(|g: &mut Gui| &mut g.video.as_mut().expect("video open").goto).on_submit(goto).width(Some(110.0)).build(k).key("video-goto"));

    let whole = col()
        .key("whole")
        .gap(2.0)
        // Same side widths as the bar below, so the ticks line up with it.
        .child(row().key("ticks-row").gap(10.0).child(el().w(84.0)).child(ticks(v)).child(el().w(80.0)))
        .child(
            row()
                .key("whole-row")
                .gap(10.0)
                .center_y()
                .child(small("Whole video").w(84.0))
                .child(timeline("video-time", v, 0.0, last_frame(v), k, |g: &mut Gui, t: f32, _done: bool| {
                    seek(g, t as f64);
                    if let Some(v) = &mut g.video {
                        recentre(v);
                    }
                }))
                .child(small(clock(v.duration, long)).w(80.0)),
        );

    let mut controls = col().key("video-controls").gap(8.0).padding(12.0).fill(panel()).border_sides([1.0, 0.0, 0.0, 0.0], border()).child(header).child(whole);
    if v.duration > FINE_FROM {
        let (start, end) = fine_window(v);
        controls = controls.child(
            row()
                .key("fine-row")
                .gap(10.0)
                .center_y()
                .child(small(clock(start, long)).w(84.0))
                .child(timeline("video-fine", v, start, end, k, |g: &mut Gui, t: f32, done: bool| {
                    // The window holds still while dragging, then re-centres on the new moment.
                    let window = g.video.as_ref().map(|v| v.window);
                    seek(g, t as f64);
                    if let (Some(v), Some(w)) = (&mut g.video, window) {
                        v.window = w; // the bar holds still under the pointer
                    }
                    if done && let Some(v) = &mut g.video {
                        recentre(v);
                    }
                }))
                .child(small(clock(end, long)).w(80.0)),
        );
    }
    let take = if g.gallery.is_some() { "Add to gallery" } else { "Use this frame" };
    controls = controls.child(
        row()
            .key("video-buttons")
            .gap(6.0)
            .center_y()
            .child(Button::new("−1 min").on_press(|g: &mut Gui| step(g, -60.0)).build(k).key("v-back60"))
            .child(Button::new("−10 s").on_press(|g: &mut Gui| step(g, -10.0)).build(k).key("v-back10"))
            .child(Button::new("−1 s").on_press(|g: &mut Gui| step(g, -1.0)).build(k).key("v-back1"))
            .child(Button::new("−1 frame").on_press(|g: &mut Gui| step_frames(g, -1)).build(k).key("v-back"))
            .child(Button::new("+1 frame").on_press(|g: &mut Gui| step_frames(g, 1)).build(k).key("v-fwd"))
            .child(Button::new("+1 s").on_press(|g: &mut Gui| step(g, 1.0)).build(k).key("v-fwd1"))
            .child(Button::new("+10 s").on_press(|g: &mut Gui| step(g, 10.0)).build(k).key("v-fwd10"))
            .child(Button::new("+1 min").on_press(|g: &mut Gui| step(g, 60.0)).build(k).key("v-fwd60"))
            .child(el().grow(1.0))
            .children((g.clip_pick.is_none()).then(|| Button::new("Make clip…").on_press(|g: &mut Gui| crate::clip_view::start_pick(g)).help("A clip of the camera shot around this moment: drawings follow the players as it plays").build(k).key("v-clip")))
            .child(
                Button::new(if v.theatre { "Show panels" } else { "Hide panels" })
                    .on_press(|g: &mut Gui| {
                        if let Some(v) = &mut g.video {
                            v.theatre = !v.theatre;
                        }
                    })
                    .help("Give the frame the whole window (F)")
                    .build(k)
                    .key("v-theatre"),
            )
            .child(Button::new(take).on_press(|g: &mut Gui| take_frame(g)).help("Enter").build(k).key("v-use"))
            .child(Button::new("Close").on_press(|g: &mut Gui, _: &mut Tx| g.video = None).help("Esc").build(k).key("v-close")),
    );
    controls = controls.children(crate::clip_view::pick_bar(g, k));
    controls = controls.child(small("← → one frame   ·   Shift ±1 s   ·   Ctrl ±10 s   ·   ↑ ↓ ±1 min   ·   Enter takes the frame   ·   F hides the panels").key("video-keys"));
    Some(col().key("video").grow(1.0).min_w(0.0).min_h(0.0).child(frame).child(controls))
}

/// The inspector while a video is open: what it is and what has been taken from it.
pub fn note(g: &Gui, k: &Kit) -> El {
    let Some(v) = &g.video else { return el() };
    let long = v.duration >= 3600.0;
    let mut body = vec![small(format!("{}  ·  {:.3} fps", clock(v.duration, long), v.fps))];
    body.push(
        small(if g.gallery.is_some() {
            "Each moment you add becomes a numbered picture in the gallery; the video stays open for the next one. Click a picture in the strip below to draw on it; “Back to video” returns here."
        } else {
            "The frame is saved next to the video as a PNG and opened for drawing. Start a gallery first to collect several moments."
        })
        .wrap(),
    );
    let mut out = col().key("video-note").child(section("s-video", "Video", body));
    if !v.taken.is_empty() {
        let moments: Vec<El> = v
            .taken
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let t = *t;
                Button::new(format!("{}. {}", i + 1, clock(t, long))).on_press(move |g: &mut Gui| seek(g, t)).help("Go back to this moment").build(k).key(format!("taken-{i}"))
            })
            .collect();
        out = out.child(section("s-taken", &format!("Taken ({})", v.taken.len()), [col().key("taken").gap(4.0).children(moments)]));
    }
    out
}
