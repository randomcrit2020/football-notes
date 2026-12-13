//! Galleries (`*.fnotes-gallery.json`): the frames of one piece of work, such as every
//! screenshot of a blog article, in order, with captions and a shared house style. Each entry is
//! an ordinary project file; the gallery only refers to it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::command::{CommandError, merge_patch};
use crate::players::Team;
use crate::style::Style;

pub const GALLERY_VERSION: u32 = 1;
pub const GALLERY_EXTENSION: &str = "fnotes-gallery.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Entry {
    pub id: String,
    /// The entry's project file, relative to the gallery file's folder when inside it.
    pub project: String,
    /// File name stem for exports (`01-<slug>.png`); unique within the gallery.
    pub slug: String,
    #[serde(default)]
    pub caption: String,
    /// Alternative text for the image (what the picture shows, for readers who can't see it).
    #[serde(default)]
    pub alt: String,
}

/// What every entry starts with, so all the pictures of an article look alike.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HouseStyle {
    /// Per drawing type (`arrow`, `ellipse`, `label`, `zone`, …, or `all`): a partial style
    /// merged into the default style of a new drawing of that type, e.g.
    /// `{"label": {"color": "#F2C230", "font": {"family": "Times New Roman", "weight": 400}}}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub styles: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Teams and kit colours for entries that have none of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<Team>,
    /// The match for entries that have none of their own; new entries get a copy.
    #[serde(rename = "match", default, skip_serializing_if = "Option::is_none")]
    pub fixture: Option<crate::fixture::Match>,
    /// What player labels say in entries without a template of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_template: Option<String>,
}

impl HouseStyle {
    /// The partial style for a drawing type: `all` first, then the type's own.
    pub fn patch_for(&self, shape_type: &str) -> Value {
        let mut out = Value::Object(Default::default());
        for key in ["all", shape_type] {
            if let Some(p) = self.styles.get(key) {
                merge_patch(&mut out, p);
            }
        }
        out
    }

    pub fn validate(&self) -> Result<(), CommandError> {
        for (kind, patch) in &self.styles {
            if !patch.is_object() {
                return Err(CommandError::Invalid(format!("house style for {kind:?} must be an object")));
            }
            let mut v = serde_json::to_value(Style::default()).expect("style serialises");
            merge_patch(&mut v, patch);
            serde_json::from_value::<Style>(v).map_err(|e| CommandError::Invalid(format!("house style for {kind:?}: {e}")))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    /// Lossless WebP.
    Webp,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ExportSettings {
    pub format: ImageFormat,
    /// Scale wider images down to this width (pixels); none keeps the source size.
    pub max_width: Option<u32>,
    /// JPEG quality, 1–100.
    pub quality: u8,
    /// Output folder, relative to the gallery file's folder when not absolute.
    pub dir: String,
    /// Also write each entry's web page (layers, live text) under `web/`, and `article-web.html`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings { format: ImageFormat::Png, max_width: None, quality: 90, dir: "export".into(), web: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Gallery {
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub house: HouseStyle,
    #[serde(default)]
    pub export: ExportSettings,
}

impl Default for Gallery {
    fn default() -> Self {
        Gallery { version: GALLERY_VERSION, title: String::new(), entries: Vec::new(), house: HouseStyle::default(), export: ExportSettings::default() }
    }
}

impl Gallery {
    pub fn load(path: &Path) -> Result<Gallery, crate::document::LoadError> {
        use crate::document::LoadError;
        let name = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| LoadError::Io(name.clone(), e))?;
        let g: Gallery = serde_json::from_str(&text).map_err(|e| LoadError::Json(name.clone(), e))?;
        if g.version > GALLERY_VERSION {
            return Err(LoadError::TooNew(name, g.version));
        }
        Ok(g)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text + "\n")
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn index_of(&self, id: &str) -> Result<usize, CommandError> {
        self.entries.iter().position(|e| e.id == id).ok_or_else(|| CommandError::NotFound(id.into()))
    }

    pub fn fresh_id(&self) -> String {
        (1..).map(|n| format!("g{n}")).find(|id| self.entry(id).is_none()).expect("ids are unbounded")
    }

    /// `base` made into a file-name-safe slug that no other entry uses.
    pub fn unique_slug(&self, base: &str, except: Option<&str>) -> String {
        let clean = slugify(base);
        let clean = if clean.is_empty() { "frame".to_string() } else { clean };
        let taken = |s: &str| self.entries.iter().any(|e| e.slug == s && Some(e.id.as_str()) != except);
        if !taken(&clean) {
            return clean;
        }
        (2..).map(|n| format!("{clean}-{n}")).find(|s| !taken(s)).expect("slugs are unbounded")
    }
}

/// Lower-case letters, digits and single dashes.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'a'..='z' | '0'..='9' => c,
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            _ => '-',
        };
        if c != '-' || !(out.is_empty() || out.ends_with('-')) {
            out.push(c);
        }
    }
    out.trim_end_matches('-').chars().take(60).collect::<String>().trim_end_matches('-').to_string()
}

const HISTORY_LIMIT: usize = 200;

/// A gallery plus the undo history of gallery edits (order, captions, entries, house style).
#[derive(Clone, Debug, Default)]
pub struct GallerySession {
    pub gallery: Gallery,
    undo: Vec<Gallery>,
    redo: Vec<Gallery>,
}

impl GallerySession {
    pub fn new(gallery: Gallery) -> GallerySession {
        GallerySession { gallery, undo: Vec::new(), redo: Vec::new() }
    }

    /// Runs an edit; on error the gallery is left as it was. A change is one undo step.
    pub fn edit<T>(&mut self, f: impl FnOnce(&mut Gallery) -> Result<T, CommandError>) -> Result<T, CommandError> {
        let before = self.gallery.clone();
        match f(&mut self.gallery) {
            Ok(v) => {
                if self.gallery != before {
                    self.undo.push(before);
                    if self.undo.len() > HISTORY_LIMIT {
                        self.undo.remove(0);
                    }
                    self.redo.clear();
                }
                Ok(v)
            }
            Err(e) => {
                self.gallery = before;
                Err(e)
            }
        }
    }

    /// Undo (or redo); false when there was nothing to step.
    pub fn step(&mut self, undo: bool) -> bool {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        match from.pop() {
            Some(g) => {
                to.push(std::mem::replace(&mut self.gallery, g));
                true
            }
            None => false,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn slugs_are_clean_and_unique() {
        assert_eq!(slugify("(10) K. Mbappé — the run!"), "10-k-mbappe-the-run");
        assert_eq!(slugify("  ---  "), "");
        let mut g = Gallery::default();
        g.entries.push(Entry { id: "g1".into(), project: "a".into(), slug: "press".into(), caption: String::new(), alt: String::new() });
        assert_eq!(g.unique_slug("Press", None), "press-2");
        assert_eq!(g.unique_slug("Press", Some("g1")), "press", "an entry keeps its own slug");
        assert_eq!(g.unique_slug("", None), "frame");
        assert_eq!(g.fresh_id(), "g2");
    }

    #[test]
    fn house_style_merges_all_then_type() {
        let house: HouseStyle = serde_json::from_value(json!({"styles": {
            "all": {"color": "#FFFFFF", "width": 0.2},
            "label": {"color": "#F2C230", "font": {"weight": 400}}
        }}))
        .unwrap();
        house.validate().unwrap();
        assert_eq!(house.patch_for("label"), json!({"color": "#F2C230", "width": 0.2, "font": {"weight": 400}}));
        assert_eq!(house.patch_for("arrow"), json!({"color": "#FFFFFF", "width": 0.2}));
        let bad: HouseStyle = serde_json::from_value(json!({"styles": {"arrow": {"color": "red"}}})).unwrap();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn edits_undo_and_roll_back() {
        let mut s = GallerySession::default();
        s.edit(|g| {
            g.title = "Pressing".into();
            Ok(())
        })
        .unwrap();
        let r: Result<(), _> = s.edit(|g| {
            g.title = "half-done".into();
            Err(CommandError::Invalid("no".into()))
        });
        assert!(r.is_err());
        assert_eq!(s.gallery.title, "Pressing");
        assert!(s.step(true));
        assert_eq!(s.gallery.title, "");
        assert!(!s.step(true));
        assert!(s.step(false));
        assert_eq!(s.gallery.title, "Pressing");
    }
}
