//! Golden-image tests on synthetic scenes (no broadcast footage). Each scene is rendered and
//! compared with `tests/golden/<name>.png`. Regenerate with `UPDATE_GOLDEN=1 cargo test`.
//! Scenes with text run only where the font they were made with (Segoe UI) is installed.

use std::path::PathBuf;

use football_notes_core::annotation::Annotation;
use football_notes_core::camera::Camera;
use football_notes_core::document::{Calibration, Document};
use football_notes_core::style::Font;
use football_notes_render::{Fonts, debug, image_from_pixmap, pixmap_from_image, render_document};
use image::{GrayImage, Luma, Rgba, RgbaImage};
use nalgebra::{Point3, Vector2};
use serde_json::{Value, json};

const W: u32 = 960;
const H: u32 = 540;

fn camera() -> Camera {
    Camera::look_at(Point3::new(-8.0, -62.0, 21.0), Point3::new(-30.0, 2.0, 0.0), 1050.0, Vector2::new(W as f64 / 2.0, H as f64 / 2.0))
}

/// Mown-stripe grass with white pitch markings.
fn frame() -> RgbaImage {
    let cam = camera();
    let mut img = RgbaImage::from_fn(W, H, |_, _| Rgba([0, 0, 0, 255]));
    for (x, y, p) in img.enumerate_pixels_mut() {
        let stripe = cam.unproject_to_height(nalgebra::Point2::new(x as f64, y as f64), 0.0).map_or(0, |w| ((w.x + 60.0) / 5.5) as i64 % 2);
        *p = if stripe == 0 { Rgba([52, 128, 58, 255]) } else { Rgba([60, 142, 66, 255]) };
    }
    let mut pm = pixmap_from_image(&img);
    debug::draw_pitch(&mut pm, &cam, 2.0, [235, 240, 235, 220]);
    image_from_pixmap(&pm)
}

fn document(annotations: Value) -> Document {
    let annotations: Vec<Annotation> = serde_json::from_value(annotations).expect("valid annotations");
    Document {
        calibration: Some(Calibration { model: "synthetic".into(), image_size: [W, H], camera: camera(), rms_error: 0.0 }),
        annotations,
        ..Document::default()
    }
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

/// Compares with the stored image; fails when more than 0.2% of pixels differ by more than 10
/// levels in any channel (antialiasing and float rounding may move a few edge pixels).
fn check(name: &str, img: &RgbaImage) {
    let path = golden_dir().join(format!("{name}.png"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() || !path.exists() {
        std::fs::create_dir_all(golden_dir()).unwrap();
        img.save(&path).unwrap();
        if std::env::var_os("UPDATE_GOLDEN").is_none() {
            eprintln!("wrote new golden {}", path.display());
        }
        return;
    }
    let want = image::open(&path).unwrap().to_rgba8();
    assert_eq!(want.dimensions(), img.dimensions(), "{name}: size changed");
    let mut bad = 0usize;
    let mut diff = RgbaImage::new(W, H);
    for ((a, b), d) in img.pixels().zip(want.pixels()).zip(diff.pixels_mut()) {
        let m = (0..4).map(|c| a.0[c].abs_diff(b.0[c])).max().unwrap();
        if m > 10 {
            bad += 1;
            *d = Rgba([255, 0, 255, 255]);
        } else {
            *d = Rgba([b.0[0] / 3, b.0[1] / 3, b.0[2] / 3, 255]);
        }
    }
    let limit = (W * H) as usize / 500;
    if bad > limit {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        img.save(out.join(format!("{name}.actual.png"))).unwrap();
        diff.save(out.join(format!("{name}.diff.png"))).unwrap();
        panic!("{name}: {bad} pixels differ (limit {limit}); see {}", out.display());
    }
}

fn render(doc: &Document, mask: Option<&GrayImage>, fonts: &mut Fonts) -> RgbaImage {
    let out = render_document(doc, &frame(), mask, fonts);
    assert!(out.skipped.is_empty(), "skipped drawings: {:?}", out.skipped);
    out.image
}

fn text_fonts() -> Option<Fonts> {
    let mut fonts = Fonts::system();
    if fonts.resolved_family(&Font::default()).as_deref() == Some("Segoe UI") {
        Some(fonts)
    } else {
        eprintln!("Segoe UI not installed; text golden skipped");
        None
    }
}

#[test]
fn arrows() {
    let doc = document(json!([
        {"id": "solid", "type": "arrow", "start": [-30, -20], "end": [-38, -2], "controls": [[-40, -16]]},
        {"id": "dashed", "type": "arrow", "line": "dashed", "start": [-22, -14], "end": [-36, 8],
         "style": {"color": "#FFE14D", "width": 0.4}},
        {"id": "wavy", "type": "arrow", "line": "wavy", "start": [-16, -22], "end": [-34, -26],
         "style": {"color": "#66CCFF", "width": 0.35}},
        {"id": "lifted", "type": "arrow", "start": [-28, 6], "end": [-50, 2], "lift": 3.0,
         "taper": 0.6, "fade": 0.4, "roll_deg": 90, "style": {"color": "#FF4D4D", "width": 0.4}},
        {"id": "rolled", "type": "arrow", "start": [-14, -4], "end": [-24, 12], "controls": [[-12, 6], [-20, 12]],
         "roll_deg": 45, "style": {"color": "#FFFFFF", "width": 0.45,
         "outline": {"color": "#000000AA", "width": 1.5}}},
        {"id": "screen", "type": "arrow", "space": "screen", "layer": "top", "start": [60, 480], "end": [260, 420],
         "controls": [[140, 400]], "style": {"color": "#FFFFFF", "width": 6}}
    ]));
    check("arrows", &render(&doc, None, &mut Fonts::empty()));
}

#[test]
fn shapes() {
    let doc = document(json!([
        {"id": "zone", "type": "zone", "points": [[-52.5, -20.16], [-36, -20.16], [-36, 20.16], [-52.5, 20.16]],
         "style": {"width": 0.15, "fill": "#FFFFFF30", "shadow": false}},
        {"id": "ring", "type": "ellipse", "center": [-30, -10], "style": {"width": 0.22}},
        {"id": "glow", "type": "ellipse", "center": [-24, -16], "glow": true, "style": {"color": "#66CCFF", "width": 0.22}},
        {"id": "filled", "type": "ellipse", "center": [-40, 4], "radius": 2.5,
         "style": {"color": "#FFE14D", "width": 0.12, "fill": "#FFE14D40"}},
        {"id": "link", "type": "link", "dashed": true, "points": [[-30, -10], [-24, -16], [-18, -8]],
         "style": {"color": "#FF4D4D", "width": 0.2}},
        {"id": "freehand", "type": "freehand", "points": [[-14, 4], [-12, 6], [-13, 9], [-10, 10], [-8, 8]],
         "style": {"color": "#FFFFFF", "width": 0.25}},
        {"id": "half", "type": "ellipse", "center": [-18, -8], "radius": 1.6, "style": {"width": 0.3, "opacity": 0.5}}
    ]));
    check("shapes", &render(&doc, None, &mut Fonts::empty()));
}

#[test]
fn spotlight() {
    let doc = document(json!([
        {"id": "spot", "type": "spotlight", "layer": "top", "dim": 0.6, "feather": 8,
         "holes": [{"kind": "circle", "center": [-30, -10], "radius": 4},
                   {"kind": "polygon", "points": [[-50, -6], [-44, -6], [-44, 6], [-50, 6]]}]}
    ]));
    check("spotlight", &render(&doc, None, &mut Fonts::empty()));
}

/// A dark "player" rectangle stands on an under-players ring and arrow; the mask puts it on top.
#[test]
fn under_players() {
    let cam = camera();
    let feet = cam.project(&Point3::new(-30.0, -10.0, 0.0)).unwrap();
    let head = cam.project(&Point3::new(-30.0, -10.0, 1.8)).unwrap();
    let (x0, x1) = ((feet.x - 9.0) as u32, (feet.x + 9.0) as u32);
    let (y0, y1) = (head.y as u32, feet.y as u32);
    let inside = |x: u32, y: u32| (x0..=x1).contains(&x) && (y0..=y1).contains(&y);
    let mut base = frame();
    for (x, y, p) in base.enumerate_pixels_mut() {
        if inside(x, y) {
            *p = Rgba([25, 25, 40, 255]);
        }
    }
    let mask = GrayImage::from_fn(W, H, |x, y| Luma([if inside(x, y) { 255 } else { 0 }]));
    let doc = document(json!([
        {"id": "ring", "type": "ellipse", "center": [-30, -10], "radius": 1.2, "style": {"width": 0.25}},
        {"id": "under", "type": "arrow", "start": [-26, -10.5], "end": [-34, -9.5], "style": {"color": "#FFE14D"}},
        {"id": "over", "type": "arrow", "layer": "over_players", "start": [-30.5, -14], "end": [-29.5, -6],
         "style": {"color": "#FF4D4D", "width": 0.3}}
    ]));
    let out = render_document(&doc, &base, Some(&mask), &mut Fonts::empty());
    assert!(out.skipped.is_empty());
    // The player's pixels survive the under-players drawings.
    let mid = ((x0 + x1) / 2, (y0 + y1) / 2 - 4);
    assert_eq!(out.image.get_pixel(mid.0, mid.1).0, [25, 25, 40, 255]);
    check("under_players", &out.image);
}

/// Without a mask, the grass key finds the "players" by colour. The pitch lines stay grass, so
/// a drawing crossing them is not cut.
#[test]
fn auto_occlusion() {
    let cam = camera();
    let mut base = frame();
    let mut players = Vec::new();
    for (i, (x, y)) in [(-30.0, -10.0), (-36.0, -4.0), (-36.0, -12.0)].into_iter().enumerate() {
        let feet = cam.project(&Point3::new(x, y, 0.0)).unwrap();
        let head = cam.project(&Point3::new(x, y, 1.8)).unwrap();
        let kit = [Rgba([230, 230, 235, 255]), Rgba([20, 20, 30, 255]), Rgba([200, 40, 50, 255])][i];
        for py in head.y as u32..=feet.y as u32 {
            for px in (feet.x - 8.0) as u32..=(feet.x + 8.0) as u32 {
                base.put_pixel(px, py, kit);
            }
        }
        players.push(((feet.x as u32), ((head.y + feet.y) / 2.0) as u32, kit));
    }
    let doc = document(json!([
        {"id": "ring", "type": "ellipse", "center": [-30, -10], "radius": 1.2, "style": {"width": 0.25}},
        {"id": "zone", "type": "zone", "points": [[-40, -16], [-33, -16], [-33, 0], [-40, 0]],
         "style": {"width": 0.15, "fill": "#FFE14D50", "color": "#FFE14D"}},
        {"id": "run", "type": "arrow", "line": "dashed", "start": [-24, -6], "end": [-44, -8], "controls": [[-34, -2]],
         "style": {"color": "#66CCFF", "width": 0.4}}
    ]));
    let mask = football_notes_render::occlusion::grass_key(&base, Some(&cam), 2.0).expect("grass found");
    for (x, y, kit) in &players {
        assert_eq!(mask.get_pixel(*x, *y).0[0], 255, "player at {x},{y} not masked");
        let out = render_document(&doc, &base, Some(&mask), &mut Fonts::empty());
        assert_eq!(out.image.get_pixel(*x, *y), kit);
    }
    // A point on the 18-yard line is grass, not an occluder.
    let on_line = cam.project(&Point3::new(-36.0, 8.0, 0.0)).unwrap();
    assert_eq!(mask.get_pixel(on_line.x as u32, on_line.y as u32).0[0], 0);
    let out = render_document(&doc, &base, Some(&mask), &mut Fonts::empty());
    assert!(out.skipped.is_empty());
    check("auto_occlusion", &out.image);
}

/// Player masks from the model: a keeper in a grass-green kit (which the grass key misses) is
/// still in front, and the mask's loose rim does not cut holes in the drawings.
#[test]
fn player_masks() {
    use football_notes_core::players::{Class, Detection, Mask, Role};
    let cam = camera();
    let mut base = frame();
    let mut detections = Vec::new();
    let mut centres = Vec::new();
    for (i, ((x, y), kit)) in [((-30.0, -10.0), [66, 150, 70]), ((-36.0, -4.0), [200, 40, 50])].into_iter().enumerate() {
        let feet = cam.project(&Point3::new(x, y, 0.0)).unwrap();
        let head = cam.project(&Point3::new(x, y, 1.8)).unwrap();
        let (x0, x1, y0, y1) = ((feet.x - 8.0) as u32, (feet.x + 8.0) as u32, head.y as u32, feet.y as u32);
        for py in y0..=y1 {
            for px in x0..=x1 {
                base.put_pixel(px, py, Rgba([kit[0], kit[1], kit[2], 255]));
            }
        }
        // The model's mask is 3 px too big all round.
        let (mx, my, mw, mh) = (x0 - 3, y0 - 3, x1 - x0 + 7, y1 - y0 + 7);
        detections.push(Detection {
            id: format!("p{}", i + 1),
            class: Class::Person,
            score: 0.9,
            bbox: [x0 as f64, y0 as f64, x1 as f64, y1 as f64],
            foot: [feet.x, feet.y],
            pitch: Some([x, y]),
            mask: Some(Mask::from_bitmap(mx, my, mw, mh, &vec![true; (mw * mh) as usize])),
            team: None,
            role: Role::Unknown,
            locked: false,
            margin: None,
            shirt: None,
            roster_id: None,
        });
        centres.push(((x0 + x1) / 2, (y0 + y1) / 2, x1 + 2));
    }
    let mut doc = document(json!([
        {"id": "ring", "type": "ellipse", "center": [-30, -10], "radius": 1.2, "style": {"width": 0.25}},
        {"id": "zone", "type": "zone", "points": [[-40, -16], [-28, -16], [-28, 0], [-40, 0]],
         "style": {"width": 0.15, "fill": "#FFE14D60", "color": "#FFE14D"}}
    ]));
    doc.detections = detections;
    let mask = football_notes_render::occlusion::occlusion_mask(&doc, &base).expect("a mask");
    for &(cx, cy, rim_x) in &centres {
        assert_eq!(mask.get_pixel(cx, cy).0[0], 255, "player at {cx},{cy} is in front");
        assert!(mask.get_pixel(rim_x, cy).0[0] < 100, "grass at the mask rim ({rim_x},{cy}) stays behind");
    }
    let out = render_document(&doc, &base, Some(&mask), &mut Fonts::empty());
    assert!(out.skipped.is_empty());
    assert_eq!(out.image.get_pixel(centres[0].0, centres[0].1).0, [66, 150, 70, 255]);
    check("player_masks", &out.image);
}

#[test]
fn labels() {
    let Some(mut fonts) = text_fonts() else { return };
    let doc = document(json!([
        {"id": "ring", "type": "ellipse", "center": [-30, -10], "style": {"color": "#F2C230", "width": 0.16}},
        {"id": "label", "type": "label", "layer": "top", "text": "(10) K. Mbappé", "target": [-30, -10],
         "style": {"color": "#F2C230", "font": {"size": 26, "weight": 400}}},
        {"id": "right", "type": "label", "layer": "top", "text": "(9) Haaland", "target": [-24, -2], "offset": [40, 50],
         "style": {"color": "#6CABDD", "font": {"size": 22, "weight": 400}}},
        {"id": "boxed", "type": "label", "layer": "top", "frame": "box", "text": "(4) Rice", "target": [-36, 2], "offset": [-60, -90]},
        {"id": "gap", "type": "distance", "from": [-30, -10], "to": [-22, -14], "style": {"width": 0.08, "font": {"size": 20}}},
        {"id": "grass", "type": "label", "on_grass": true, "text": "OFFSIDE", "target": [-40, 8], "angle_deg": 90,
         "grass_size": 2.0, "style": {"text_color": "#FFFFFFD0", "shadow": false}},
        {"id": "screen", "type": "label", "space": "screen", "layer": "top", "text": "Build-up", "target": [860, 40],
         "offset": [0, 0], "pointer": false, "frame": "box", "style": {"fill": "#C8102ED0", "font": {"size": 24, "weight": 600}}}
    ]));
    check("labels", &render(&doc, None, &mut fonts));
}

#[test]
fn uncalibrated_pitch_drawings_are_skipped() {
    let mut doc = document(json!([
        {"id": "pitch", "type": "ellipse", "center": [0, 0]},
        {"id": "screen", "type": "ellipse", "space": "screen", "center": [100, 100], "radius": 20, "style": {"width": 3}}
    ]));
    doc.calibration = None;
    let out = render_document(&doc, &frame(), None, &mut Fonts::empty());
    assert_eq!(out.skipped.len(), 1);
    assert_eq!(out.skipped[0].id, "pitch");
    assert_ne!(out.image.get_pixel(120, 100), frame().get_pixel(120, 100));
}
