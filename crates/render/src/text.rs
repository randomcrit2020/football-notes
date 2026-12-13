//! Fonts and text outlines: system fonts plus any font folder (the Google Fonts cache).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use football_notes_core::style::Font;
use rustybuzz::ttf_parser;

/// Families tried after the requested one.
const FALLBACKS: [&str; 6] = ["Segoe UI", "Arial", "Helvetica", "DejaVu Sans", "Liberation Sans", "Noto Sans"];

/// Shaped text as filled contours, in pixels: origin at the left end of the baseline, y down.
#[derive(Clone, Debug, Default)]
pub struct TextShape {
    pub contours: Vec<Vec<[f64; 2]>>,
    pub advance: f64,
    /// Above the baseline (positive).
    pub ascent: f64,
    /// Below the baseline (positive).
    pub descent: f64,
    /// Height of capital letters (positive).
    pub cap_height: f64,
}

type FaceKey = (String, u16, bool);
/// Font file bytes and the face index inside it.
type FaceData = (Arc<Vec<u8>>, u32);

pub struct Fonts {
    db: fontdb::Database,
    faces: HashMap<FaceKey, Option<FaceData>>,
}

impl Fonts {
    /// Installed system fonts.
    pub fn system() -> Fonts {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Fonts { db, faces: HashMap::new() }
    }

    /// No fonts until some are loaded (tests, sandboxes).
    pub fn empty() -> Fonts {
        Fonts { db: fontdb::Database::new(), faces: HashMap::new() }
    }

    pub fn load_file(&mut self, path: &Path) -> std::io::Result<()> {
        self.db.load_font_file(path)?;
        self.faces.clear();
        Ok(())
    }

    /// Every font file in `dir` and its subfolders (a missing folder adds nothing).
    pub fn load_dir(&mut self, dir: &Path) {
        if dir.is_dir() {
            self.db.load_fonts_dir(dir);
            self.faces.clear();
        }
    }

    /// Family names of the faces loaded from files under `dir`.
    pub fn families_in(&self, dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = self
            .db
            .faces()
            .filter(|f| matches!(&f.source, fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) if p.starts_with(dir)))
            .filter_map(|f| f.families.first().map(|(name, _)| name.clone()))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// A face of this family is loaded (names compared without case).
    pub fn has_family(&self, family: &str) -> bool {
        self.db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(family)))
    }

    /// The font file a family/weight/style draws with, when that family itself is loaded (not a
    /// fallback): for embedding in a web page.
    pub fn exact_face(&mut self, font: &Font) -> Option<Arc<Vec<u8>>> {
        if !self.has_family(&font.family) {
            return None;
        }
        self.face(font).map(|(data, _)| data)
    }

    pub fn has_any(&self) -> bool {
        self.db.faces().next().is_some()
    }

    fn face(&mut self, font: &Font) -> Option<FaceData> {
        let key = (font.family.clone(), font.weight, font.italic);
        if let Some(hit) = self.faces.get(&key) {
            return hit.clone();
        }
        let mut families = vec![fontdb::Family::Name(&font.family)];
        families.extend(FALLBACKS.iter().map(|f| fontdb::Family::Name(f)));
        families.push(fontdb::Family::SansSerif);
        let query = fontdb::Query {
            families: &families,
            weight: fontdb::Weight(font.weight),
            stretch: fontdb::Stretch::Normal,
            style: if font.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        };
        let found = self.db.query(&query).and_then(|id| self.db.with_face_data(id, |data, index| (Arc::new(data.to_vec()), index)));
        self.faces.insert(key, found.clone());
        found
    }

    /// The family that would actually be used for `font`, after fallbacks.
    pub fn resolved_family(&mut self, font: &Font) -> Option<String> {
        let (data, index) = self.face(font)?;
        let face = ttf_parser::Face::parse(&data, index).ok()?;
        face.names()
            .into_iter()
            .filter(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
            .find_map(|n| n.to_string())
    }

    /// Shapes one line of text at `size` pixels (em size). `None` when no font is available.
    pub fn shape(&mut self, text: &str, font: &Font, size: f64) -> Option<TextShape> {
        let (data, index) = self.face(font)?;
        let mut face = rustybuzz::Face::from_slice(&data, index)?;
        // A variable font (most Google Fonts): set its weight axis to the asked-for weight.
        let wght = ttf_parser::Tag::from_bytes(b"wght");
        if let Some(axis) = face.variation_axes().into_iter().find(|a| a.tag == wght) {
            let value = (font.weight as f32).clamp(axis.min_value, axis.max_value);
            face.set_variations(&[rustybuzz::Variation { tag: wght, value }]);
        }
        let scale = size / face.units_per_em() as f64;
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(text);
        let glyphs = rustybuzz::shape(&face, &[], buf);
        let mut out = TextShape {
            ascent: face.ascender() as f64 * scale,
            descent: -(face.descender() as f64) * scale,
            cap_height: face.capital_height().map_or(face.ascender() as f64 * 0.7, |c| c as f64) * scale,
            ..TextShape::default()
        };
        let mut pen = 0.0;
        for (info, pos) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
            let mut b = Flattener { contours: Vec::new(), current: Vec::new(), last: [0.0, 0.0], scale, dx: pen + pos.x_offset as f64, dy: pos.y_offset as f64 };
            if face.outline_glyph(ttf_parser::GlyphId(info.glyph_id as u16), &mut b).is_some() {
                b.finish();
                out.contours.extend(b.contours);
            }
            pen += pos.x_advance as f64;
        }
        out.advance = pen * scale;
        Some(out)
    }
}

/// Turns glyph outlines into polylines (curves split into short segments), scaled to pixels.
struct Flattener {
    contours: Vec<Vec<[f64; 2]>>,
    current: Vec<[f64; 2]>,
    last: [f64; 2],
    scale: f64,
    dx: f64,
    dy: f64,
}

impl Flattener {
    fn px(&self, x: f32, y: f32) -> [f64; 2] {
        [(self.dx + x as f64) * self.scale, -(self.dy + y as f64) * self.scale]
    }

    fn push(&mut self, p: [f64; 2]) {
        self.current.push(p);
        self.last = p;
    }

    fn finish(&mut self) {
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        }
        self.current.clear();
    }
}

const CURVE_STEPS: usize = 8;

impl ttf_parser::OutlineBuilder for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        let p = self.px(x, y);
        self.push(p);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.px(x, y);
        self.push(p);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p0, p1, p2) = (self.last, self.px(x1, y1), self.px(x, y));
        for i in 1..=CURVE_STEPS {
            let t = i as f64 / CURVE_STEPS as f64;
            let u = 1.0 - t;
            self.push([u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0], u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1]]);
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (p0, p1, p2, p3) = (self.last, self.px(x1, y1), self.px(x2, y2), self.px(x, y));
        for i in 1..=CURVE_STEPS {
            let t = i as f64 / CURVE_STEPS as f64;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.push([a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]]);
        }
    }

    fn close(&mut self) {
        self.finish();
    }
}
