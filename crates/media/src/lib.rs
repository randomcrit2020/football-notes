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
