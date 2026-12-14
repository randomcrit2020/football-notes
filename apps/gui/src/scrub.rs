//! Frames for the video view, from a thread of their own so scrubbing never waits for the App
//! (calibration, detection) and never holds its lock.
//!
//! One ffmpeg process stays open and is read forward (`FrameReader`): the next frame costs a few
//! milliseconds, where starting ffmpeg for a single frame costs about 200 ms. Frames already
//! decoded are kept in a cache, so stepping back over them is instant; stepping back past the
//! cache restarts a little earlier, so the following steps back are cached too. Requests that
//! queue up while a frame decodes are skipped: only the newest is decoded.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use football_notes_media::{FrameReader, Probe};

use crate::state::{Done, Waker};

/// Read forward from the open reader up to this many frames rather than start a new ffmpeg
/// (reading one costs a few ms; starting ffmpeg about 200 ms).
const READ_FORWARD: u64 = 50;
/// When stepping back past the cache, start this many frames earlier.
const BACKFILL: u64 = 48;
/// Memory for decoded frames.
const CACHE_BYTES: usize = 640 << 20;
/// Frames wider than this are scaled down for viewing (the frame taken is always full size).
const MAX_WIDTH: u32 = 1920;

pub type Frame = Arc<Vec<u8>>;

/// Decodes frames by index and keeps the recent ones.
pub struct Decoder {
    path: PathBuf,
    fps: f64,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    reader: Option<FrameReader>,
    cache: BTreeMap<u64, Frame>,
    /// How many ffmpeg processes have been started (for tests and the status line).
    pub starts: u32,
}

impl Decoder {
    pub fn new(path: PathBuf, p: Probe) -> Decoder {
        let (mut width, mut height) = (p.width.max(2), p.height.max(2));
        if width > MAX_WIDTH {
            height = ((height as f64 * MAX_WIDTH as f64 / width as f64 / 2.0).round() as u32 * 2).max(2);
            width = MAX_WIDTH;
        }
        let frames = ((p.duration * p.fps).floor() as u64).max(1);
        Decoder { path, fps: p.fps, width, height, frames, reader: None, cache: BTreeMap::new(), starts: 0 }
    }

    fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Frame `n` (clamped to the video).
    pub fn frame(&mut self, n: u64) -> Result<(u64, Frame), String> {
        let n = n.min(self.frames - 1);
        if let Some(f) = self.cache.get(&n) {
            return Ok((n, f.clone()));
        }
        let forward = self.reader.as_ref().is_some_and(|r| r.next <= n && n - r.next <= READ_FORWARD);
        if !forward {
            // Stepping back (the next frame is cached, this one isn't): start earlier so the
            // steps after this one are cached too.
            let start = if self.cache.contains_key(&(n + 1)) { n.saturating_sub(BACKFILL) } else { n };
            self.reader = None; // stop the old ffmpeg first
            self.reader = Some(FrameReader::open(&self.path, start, self.fps, self.width, self.height).map_err(|e| e.to_string())?);
            self.starts += 1;
        }
        let mut last = None;
        while let Some(r) = self.reader.as_mut() {
            let index = r.next;
            match r.read().map_err(|e| e.to_string())? {
                Some(bytes) => {
                    let f: Frame = Arc::new(bytes);
                    self.cache.insert(index, f.clone());
                    last = Some((index, f.clone()));
                    if index >= n {
                        break;
                    }
                }
                None => {
                    // Past the end (the duration was a little long): the last frame there is.
                    self.reader = None;
                    self.frames = self.frames.min(index.max(1));
                }
            }
        }
        self.evict(n);
        last.or_else(|| self.cache.range(..=n).next_back().map(|(i, f)| (*i, f.clone()))).ok_or_else(|| format!("no frame {n} in {}", self.path.display()))
    }

    /// Keeps the cache within its budget, dropping the frames farthest from `n`.
    fn evict(&mut self, n: u64) {
        let max = (CACHE_BYTES / self.frame_bytes().max(1)).max(8);
        while self.cache.len() > max {
            let (first, last) = (*self.cache.keys().next().unwrap(), *self.cache.keys().next_back().unwrap());
            let far = if n.abs_diff(first) > n.abs_diff(last) { first } else { last };
            self.cache.remove(&far);
        }
    }
}

/// Where decoded frames go: the GUI's inbox, and the waker that tells it to look.
#[derive(Clone)]
pub struct Sink {
    pub inbox: Arc<Mutex<Vec<Done>>>,
    pub waker: Arc<Mutex<Option<Waker>>>,
}

impl Sink {
    pub fn send(&self, d: Done) {
        self.inbox.lock().unwrap().push(d);
        if let Some(w) = self.waker.lock().unwrap().as_ref() {
            w();
        }
    }
}

/// The frame source for one open video: a thread, or (headless tests) the caller's thread.
pub struct Scrub {
    tx: Option<Sender<(u64, u64)>>,
    inline: Option<(Decoder, Sink)>,
    pub frames: u64,
}

impl Scrub {
    pub fn new(path: PathBuf, p: Probe, sink: Sink, threaded: bool) -> Scrub {
        let d = Decoder::new(path, p);
        let frames = d.frames;
        if !threaded {
            return Scrub { tx: None, inline: Some((d, sink)), frames };
        }
        let (tx, rx) = channel();
        std::thread::Builder::new().name("football-notes video".into()).spawn(move || run(rx, d, sink)).expect("video thread");
        Scrub { tx: Some(tx), inline: None, frames }
    }

    /// Asks for frame `n`; the answer arrives in the inbox as `Done::VideoFrame` tagged `seq`.
    pub fn show(&mut self, seq: u64, n: u64) {
        if let Some(tx) = &self.tx {
            let _ = tx.send((seq, n));
        } else if let Some((d, sink)) = &mut self.inline {
            let r = d.frame(n);
            sink.send(done(seq, r, d));
        }
    }
}

fn done(seq: u64, r: Result<(u64, Frame), String>, d: &Decoder) -> Done {
    Done::VideoFrame { seq, frame: r.map(|(index, bytes)| (index, d.width, d.height, bytes)), starts: d.starts }
}

fn run(rx: Receiver<(u64, u64)>, mut d: Decoder, sink: Sink) {
    while let Ok(first) = rx.recv() {
        // Only the newest request matters: a drag sends one per pixel.
        let (seq, n) = rx.try_iter().last().unwrap_or(first);
        let r = d.frame(n);
        sink.send(done(seq, r, &d));
    }
    // The video was closed: dropping the decoder stops ffmpeg.
}
