//! A synthetic calibrated project (green frame, hand-set camera) so the API can be tested
//! without models.

use std::path::{Path, PathBuf};

use football_notes_core::Camera;
use football_notes_core::document::{Calibration, Document, Media, MediaKind};
use nalgebra::{Point3, Vector2};

pub fn project(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let frame = dir.join("frame.png");
    image::RgbImage::from_pixel(960, 540, image::Rgb([60, 140, 60])).save(&frame).unwrap();
    let camera = Camera::look_at(Point3::new(-8.0, -62.0, 21.0), Point3::new(-30.0, 2.0, 0.0), 1050.0, Vector2::new(480.0, 270.0));
    let doc = Document {
        media: Some(Media { path: "frame.png".into(), kind: MediaKind::Image, frame_time: None, source: None }),
        calibration: Some(Calibration { model: "manual".into(), image_size: [960, 540], camera, rms_error: 0.0 }),
        ..Document::default()
    };
    let path = dir.join("test.fnotes.json");
    doc.save(&path).unwrap();
    path
}
