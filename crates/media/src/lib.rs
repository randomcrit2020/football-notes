//! Image loading and video probe/seek/frame grab via the ffmpeg CLI (which must be on PATH).

use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ffmpeg was not found on PATH (it is needed for video); install it and try again")]
    NoFfmpeg,
    #[error("ffmpeg failed on {0}: {1}")]
    Ffmpeg(String, String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Whether a file is a video, judging by its extension.
pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mkv" | "mov" | "ts" | "m2ts" | "webm" | "avi" | "m4v"))
}

/// Writes the frame of `video` at `seconds` to `out` (PNG by its extension), at full resolution.
pub fn grab_frame(video: &Path, seconds: f64, out: &Path) -> Result<(), Error> {
    if !(seconds.is_finite() && seconds >= 0.0) {
        return Err(Error::Ffmpeg(video.display().to_string(), format!("bad time {seconds}")));
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // `-ss` before `-i` seeks fast to the nearest keyframe before the time and then decodes to
    // the exact frame.
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-ss", &format!("{seconds:.3}"), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-update", "1"])
        .arg(out)
        .stdin(Stdio::null())
        .output();
    let output = match result {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NoFfmpeg),
        Err(e) => return Err(e.into()),
    };
    if !output.status.success() || !out.is_file() {
        let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if msg.is_empty() { "no frame at that time (past the end?)".to_string() } else { msg };
        return Err(Error::Ffmpeg(video.display().to_string(), msg));
    }
    Ok(())
}

/// A video's length in seconds (ffprobe).
pub fn duration(video: &Path) -> Result<f64, Error> {
    let result = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1"])
        .arg(video)
        .stdin(Stdio::null())
        .output();
    let output = match result {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NoFfmpeg),
        Err(e) => return Err(e.into()),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse::<f64>().map_err(|_| Error::Ffmpeg(video.display().to_string(), String::from_utf8_lossy(&output.stderr).trim().to_string()))
}

/// What the video player needs to know about a video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probe {
    /// Seconds.
    pub duration: f64,
    /// Frames per second of the first video stream (its average rate, e.g. 25, 50 or 29.97).
    pub fps: f64,
    pub width: u32,
    pub height: u32,
}

/// Duration, frame rate and size in one ffprobe run.
pub fn probe(video: &Path) -> Result<Probe, Error> {
    let result = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "format=duration:stream=width,height,avg_frame_rate", "-of", "default=noprint_wrappers=1"])
        .arg(video)
        .stdin(Stdio::null())
        .output();
    let output = match result {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NoFfmpeg),
        Err(e) => return Err(e.into()),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let bad = || Error::Ffmpeg(video.display().to_string(), format!("not a video: {}", String::from_utf8_lossy(&output.stderr).trim()));
    let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=').map(str::trim));
    let rate = |s: &str| match s.split_once('/') {
        Some((n, d)) => n.parse::<f64>().ok().zip(d.parse::<f64>().ok()).filter(|(_, d)| *d > 0.0).map(|(n, d)| n / d),
        None => s.parse().ok(),
    };
    let probe = Probe {
        duration: field("duration").and_then(|s| s.parse().ok()).ok_or_else(bad)?,
        fps: field("avg_frame_rate").and_then(rate).filter(|r: &f64| r.is_finite() && *r > 0.0).unwrap_or(25.0),
        width: field("width").and_then(|s| s.parse().ok()).ok_or_else(bad)?,
        height: field("height").and_then(|s| s.parse().ok()).ok_or_else(bad)?,
    };
    Ok(probe)
}

/// The time to ask ffmpeg for so that frame `n` (at `fps`) is the one it returns: ffmpeg's exact
/// seek returns the first frame at or after the time, so half a frame early is safe either way.
pub fn seek_time(n: u64, fps: f64) -> f64 {
    ((n as f64 - 0.5) / fps).max(0.0)
}

/// Frame `n`'s time rounded down to the millisecond, for storing: a later seek to it still
/// lands on frame `n`.
pub fn frame_time(n: u64, fps: f64) -> f64 {
    (n as f64 / fps * 1000.0).floor() / 1000.0
}

/// Frames of a video in order from a start frame, as raw RGBA, from one ffmpeg process.
///
/// Starting ffmpeg and opening the file is most of the cost of a single frame (about 200 ms for
/// a 1080p recording on a network share); after that each further frame takes a few
/// milliseconds. So a viewer keeps one reader open and steps forward through it, and opens a
/// new one only to jump. Dropping the reader stops ffmpeg.
pub struct FrameReader {
    child: std::process::Child,
    out: std::process::ChildStdout,
    pub width: u32,
    pub height: u32,
    /// Index of the frame the next `read` returns.
    pub next: u64,
}

impl FrameReader {
    /// Starts at frame `start` (at `fps`), scaled to `width`×`height`.
    pub fn open(video: &Path, start: u64, fps: f64, width: u32, height: u32) -> Result<FrameReader, Error> {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-nostdin", "-ss", &format!("{:.6}", seek_time(start, fps)), "-i"])
            .arg(video)
            .args(["-an", "-sn", "-dn", "-vf", &format!("scale={width}:{height}:flags=bilinear"), "-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NoFfmpeg),
            Err(e) => return Err(e.into()),
        };
        let out = child.stdout.take().expect("stdout is piped");
        Ok(FrameReader { child, out, width, height, next: start })
    }

    /// The next frame, or `None` past the end of the video.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>, Error> {
        use std::io::Read;
        let mut buf = vec![0u8; self.width as usize * self.height as usize * 4];
        let mut filled = 0;
        while filled < buf.len() {
            match self.out.read(&mut buf[filled..])? {
                0 if filled == 0 => return Ok(None),
                0 => return Ok(None), // a cut-off last frame
                n => filled += n,
            }
        }
        self.next += 1;
        Ok(Some(buf))
    }
}

impl Drop for FrameReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
/// The frame at `seconds` as PNG bytes, scaled down to `max_width` (for scrubbing previews).
pub fn preview_frame(video: &Path, seconds: f64, max_width: u32) -> Result<Vec<u8>, Error> {
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{:.3}", seconds.max(0.0)), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", &format!("scale='min({max_width},iw)':-2"), "-f", "image2pipe", "-vcodec", "png", "-"])
        .stdin(Stdio::null())
        .output();
    let output = match result {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NoFfmpeg),
        Err(e) => return Err(e.into()),
    };
    if !output.status.success() || output.stdout.is_empty() {
        return Err(Error::Ffmpeg(video.display().to_string(), String::from_utf8_lossy(&output.stderr).trim().to_string()));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_extensions() {
        assert!(is_video(Path::new("clip.MP4")));
        assert!(is_video(Path::new("a/b/match.mkv")));
        assert!(!is_video(Path::new("frame.png")));
    }
}
