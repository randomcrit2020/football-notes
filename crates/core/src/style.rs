//! Colours and drawing styles.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// sRGB colour with alpha, written as `#RRGGBB` or `#RRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    /// Same colour with its alpha multiplied by `k` (0–1).
    pub fn faded(self, k: f64) -> Color {
        Color { a: (self.a as f64 * k.clamp(0.0, 1.0)).round() as u8, ..self }
    }

    pub fn parse(s: &str) -> Option<Color> {
        let h = s.strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            6 => Some(Color::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(Color::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            3 => {
                let n = |i: usize| u8::from_str_radix(h.get(i..i + 1)?, 16).ok().map(|v| v * 17);
                Some(Color::rgb(n(0)?, n(1)?, n(2)?))
            }
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl schemars::JsonSchema for Color {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^#([0-9A-Fa-f]{3}|[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$",
            "description": "sRGB colour as #RRGGBB, or #RRGGBBAA with alpha (00 transparent, FF opaque).",
            "examples": ["#FFFFFF", "#FFE14D80"]
        })
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Color::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("bad colour {s:?}, expected #RRGGBB or #RRGGBBAA")))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Outline {
    pub color: Color,
    /// Pixels.
    pub width: f64,
}

impl Default for Outline {
    fn default() -> Self {
        Outline { color: Color::rgba(0, 0, 0, 200), width: 2.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Font {
    /// Family name; the first installed match of this, then common sans-serif fonts, is used.
    pub family: String,
    /// Pixels for screen text, metres for text painted on the grass.
    pub size: f64,
    pub weight: u16,
    pub italic: bool,
}

impl Default for Font {
    fn default() -> Self {
        Font { family: "Segoe UI".into(), size: 30.0, weight: 700, italic: false }
    }
}

/// Shared look of a drawing. Units of `width` follow the drawing's space: metres on the pitch,
/// pixels on the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Style {
    pub color: Color,
    /// Line width: an arrow's shaft, a ring, a zone's edge. Metres on the pitch (arrows: about
    /// 0.15 narrow, 0.35 normal, 0.6 wide), pixels on the screen. The arrowhead scales with it.
    pub width: f64,
    /// Multiplies every alpha of the drawing.
    pub opacity: f64,
    pub outline: Option<Outline>,
    /// Soft drop shadow (on the grass for lifted arrows).
    pub shadow: bool,
    /// Fill for zones, ellipses and label boxes.
    pub fill: Option<Color>,
    pub font: Font,
    pub text_color: Color,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            color: Color::WHITE,
            width: 0.35,
            opacity: 1.0,
            outline: None,
            shadow: true,
            fill: None,
            font: Font::default(),
            text_color: Color::WHITE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_round_trip() {
        assert_eq!(Color::parse("#66CCFF"), Some(Color::rgb(0x66, 0xCC, 0xFF)));
        assert_eq!(Color::parse("#fff"), Some(Color::WHITE));
        assert_eq!(Color::parse("#00000080").unwrap().a, 0x80);
        assert_eq!(Color::rgba(1, 2, 3, 4).to_hex(), "#01020304");
        assert!(Color::parse("66CCFF").is_none());
        let json = serde_json::to_string(&Color::rgb(255, 0, 0)).unwrap();
        assert_eq!(json, "\"#FF0000\"");
    }
}
