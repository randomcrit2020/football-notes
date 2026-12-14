//! `football-notes track`: one shot of a video made into a clip, the way the app makes one: the
//! camera for every frame and the players followed through it (`<out>/<video>-<from>-<to>.clip.json`,
//! which the app opens). It writes a video with the pitch lines and every player's track id
//! (to check the camera holds still on the grass and the ids don't swap), and with `--follow`, a
//! project in which a ring, a label and a route trail follow one player, exported as a video.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use football_notes_api::clip::{self, Analysis, ClipData, ClipTrack};
use football_notes_core::annotation::{Annotation, FollowSpan};
use football_notes_core::document::{Calibration, Clip, Document, Media, MediaKind};
use football_notes_media::{FrameReader, VideoWriter};
use football_notes_render::{Fonts, debug, image_from_pixmap, occlusion, pixmap_from_image, render_document};
use football_notes_vision::runtime::Provider;
use image::RgbaImage;
use nalgebra::Point3;
use serde_json::json;

pub struct Args {
    pub video: PathBuf,
    /// First and last frame of the shot (both included).
    pub from: u64,
    pub to: u64,
    pub out: PathBuf,
    /// Follow the player nearest this pixel in the first frame …
    pub follow: Option<[f64; 2]>,
    /// … or this track id.
    pub follow_track: Option<usize>,
    pub label: Option<String>,
    pub models: PathBuf,
    pub providers: &'static [Provider],
    pub redo: bool,
}

pub fn run(a: Args) -> Result<()> {
    if a.to < a.from {
        bail!("--to must not be before --from");
    }
    std::fs::create_dir_all(&a.out)?;
    let probe = football_notes_media::probe(&a.video)?;
    let n = (a.to - a.from + 1) as usize;
    println!("shot: frames {}–{} ({n} frames, {:.3}s–{:.3}s at {:.3} fps, {}×{})", a.from, a.to, a.from as f64 / probe.fps, a.to as f64 / probe.fps, probe.fps, probe.width, probe.height);

    // What the models found in every frame: slow, so kept for the next run.
    let cache = a.out.join("analysis.json");
    let video = a.video.display().to_string();
    let cached: Option<Analysis> = (!a.redo).then(|| std::fs::read(&cache).ok().and_then(|b| serde_json::from_slice(&b).ok())).flatten().filter(|c: &Analysis| c.video == video && c.from == a.from && c.to == a.to);
    let an = match cached {
        Some(c) => {
            println!("analysis: from {}", cache.display());
            c
        }
        None => {
            let t = Instant::now();
            let an = clip::detect(&a.video, a.from, a.to, &a.models, a.providers, &mut |p| {
                if let clip::Progress::Frames { done, total } = p
                    && (done % 60 == 0 || done == total)
                {
                    eprintln!("  {}", p.describe());
                }
                true
            })?;
            println!("analysis: {n} frames in {:.1}s", t.elapsed().as_secs_f64());
            std::fs::write(&cache, serde_json::to_vec(&an)?)?;
            an
        }
    };

    let (data, r) = clip::solve(&a.video, &an, &mut |_| true)?;
    println!("painted lines: median {} samples a frame; lines off by {:.1} px before, {:.1} px after (median RMS, 1080p)", r.line_samples, r.lines_before, r.lines_after);
    println!(
        "camera: position ({:.1}, {:.1}, {:.1}) m, lens distortion {:+.3}; {} frames calibrated alone, {} fitted, {} filled, {} missing; median fit error {:.1} px (1080p)",
        r.camera_position[0], r.camera_position[1], r.camera_position[2], r.lens_distortion, r.calibrated_alone, r.fitted, r.filled, r.missing, r.fit_error
    );
    println!("wobble (frame-to-frame jitter at the picture centre): each frame alone {:.2} px, one position {:.2} px, smoothed {:.2} px", r.wobble_alone, r.wobble_fitted, r.wobble);
    let mut lengths: Vec<usize> = data.tracks.iter().map(|t| t.path.len()).collect();
    lengths.sort_unstable();
    println!("players: {} tracks; {} through the whole shot; median length {} frames [{:.1}s]", r.tracks, r.whole_clip_tracks, lengths.get(lengths.len() / 2).copied().unwrap_or(0), r.seconds);
    let data_path = a.out.join(clip::data_file(&a.video, a.from, a.to).file_name().expect("a file name"));
    data.save(&data_path)?;
    println!("wrote {}", data_path.display());

    render_debug(&a, &data, &a.out.join("debug.mp4"))?;

    let followed = match (a.follow_track, a.follow) {
        (Some(id), _) => Some(data.track(id as u32).with_context(|| format!("no track {id}"))?),
        (None, Some(px)) => {
            let pick = nearest_track(&data, px).context("no player near that point in the first frames")?;
            println!("following track {} (nearest to {:.0},{:.0})", pick.id, px[0], px[1]);
            Some(pick)
        }
        _ => None,
    };
    if let Some(t) = followed {
        let label = a.label.clone().unwrap_or_else(|| format!("Player {}", t.id));
        follow_project(&a, &data, &data_path, t, &label)?;
    }
    Ok(())
}

/// The track nearest `px` (pixels) in the first frames it can be seen in.
fn nearest_track(data: &ClipData, px: [f64; 2]) -> Option<&ClipTrack> {
    (0..30.min(data.len())).find_map(|f| {
        let cam = data.cameras[f]?;
        data.tracks
            .iter()
            .filter_map(|t| {
                let p = t.at(f)?;
                let q = cam.project(&Point3::new(p[0], p[1], 0.0))?;
                Some((((q.x - px[0]).powi(2) + (q.y - px[1]).powi(2)).sqrt(), t))
            })
            .filter(|(d, _)| *d < 60.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, t)| t)
    })
}

fn annotation(v: serde_json::Value) -> Annotation {
    serde_json::from_value(v).expect("a valid drawing")
}

/// A clip project in which a ring, a label and a route trail follow track `t`, saved as
/// `<out>/follow-<id>.fnotes.json` and exported as `<out>/follow-<id>.mp4`.
fn follow_project(a: &Args, data: &ClipData, data_path: &Path, t: &ClipTrack, label: &str) -> Result<()> {
    let follow = json!([FollowSpan { from: 0, track: t.id }]);
    let mut doc = Document {
        media: Some(Media { path: data.video.clone(), kind: MediaKind::Video, frame_time: None, source: None }),
        teams: data.teams.clone(),
        clip: Some(Clip { data: data_path.file_name().expect("a file name").to_string_lossy().into_owned(), from: data.from, to: data.to, fps: data.fps, frame: 0, fixes: Vec::new() }),
        ..Document::default()
    };
    let start = t.held(0);
    let drawings = [
        json!({"id": "route", "type": "trail", "from": t.start, "follow": follow, "style": {"color": "#FFD23F", "width": 0.45, "opacity": 0.85, "shadow": false}}),
        json!({"id": "ring", "type": "ellipse", "center": start, "radius": 1.0, "follow": follow, "style": {"color": "#FFD23F", "width": 0.16, "shadow": false}}),
        json!({"id": "name", "type": "label", "layer": "top", "text": label, "target": start, "follow": follow, "style": {"color": "#FFD23F", "font": {"size": 24.0, "weight": 700}}}),
    ];
    doc.annotations = drawings.into_iter().map(annotation).collect();
    clip::show_frame(&mut doc, data, 0);
    let project = a.out.join(format!("follow-{}.fnotes.json", t.id));
    doc.save(&project)?;
    println!("wrote {}", project.display());
    let out = a.out.join(format!("follow-{}.mp4", t.id));
    let t0 = Instant::now();
    let mut fonts = football_notes_api::fonts::load();
    clip::export(&doc, data, &a.video, &out, None, &mut fonts, &mut |_, _| true)?;
    println!("wrote {} [{:.1}s]", out.display(), t0.elapsed().as_secs_f64());
    Ok(())
}

/// Every frame with the pitch lines as the camera draws them and each player's track id in their
/// team's colour (faint where the tracker only guesses where they are).
fn render_debug(a: &Args, data: &ClipData, path: &Path) -> Result<()> {
    let (w, h) = (data.size[0], data.size[1]);
    let t0 = Instant::now();
    let mut reader = FrameReader::open(&a.video, data.from, data.fps, w, h)?;
    let mut writer = VideoWriter::create(path, w, h, data.fps)?;
    let mut fonts = Fonts::system();
    let kit = |team: &Option<String>| -> String { team.as_ref().and_then(|t| data.teams.iter().find(|x| &x.id == t)).and_then(|t| t.kit.first()).map_or("#FF00FF".into(), |c| c.to_hex()) };
    for i in 0..data.len() {
        let Some(rgba) = reader.read()? else { bail!("the video ends early") };
        let Some(cam) = data.cameras[i] else {
            writer.write(&rgba)?;
            continue;
        };
        let frame = RgbaImage::from_raw(w, h, rgba).expect("frame size");
        let mut doc = Document { calibration: Some(Calibration::new("clip", data.size, cam, 0.0)), detections: data.detections[i].clone(), teams: data.teams.clone(), ..Document::default() };
        for t in &data.tracks {
            let Some(p) = t.at(i) else { continue };
            let seen = doc.detections.iter().any(|d| d.id == format!("t{}", t.id));
            doc.annotations.push(annotation(json!({
                "type": "label", "layer": "top", "text": t.id.to_string(), "target": p,
                "offset": [0.0, 18.0], "pointer": false, "frame": "box", "gap": 0.0,
                "style": {"color": kit(&t.team), "fill": format!("{}{}", kit(&t.team), if seen { "E6" } else { "70" }), "shadow": false,
                          "font": {"size": 14.0, "weight": 700}, "text_color": "#FFFFFF"}
            })));
        }
        let mask = occlusion::occlusion_mask(&doc, &frame);
        let out = render_document(&doc, &frame, mask.as_ref(), &mut fonts);
        let mut pm = pixmap_from_image(&out.image);
        debug::draw_pitch(&mut pm, &cam, 1.5, [255, 230, 0, 150]);
        writer.write(image_from_pixmap(&pm).as_raw())?;
    }
    writer.finish()?;
    println!("wrote {} [{:.1}s]", path.display(), t0.elapsed().as_secs_f64());
    Ok(())
}
