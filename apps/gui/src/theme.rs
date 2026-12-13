//! Colours and small building blocks shared by the panels.

use rune::{Color, El, TextStyle, col, row, text};

// Rune colours are linear light; these are written in sRGB and decoded.
pub fn bg() -> Color {
    Color::srgb(0x16171A)
}
/// Behind the picture: darker than the panels so the frame stands out.
pub fn stage() -> Color {
    Color::srgb(0x0E0F11)
}
pub fn panel() -> Color {
    Color::srgb(0x1E2024)
}
pub fn card() -> Color {
    Color::srgb(0x272A2F)
}
pub fn card_hover() -> Color {
    Color::srgb(0x30343A)
}
pub fn border() -> Color {
    Color::srgb(0x34373D)
}
pub fn text_color() -> Color {
    Color::srgb(0xE8EAED)
}
pub fn muted() -> Color {
    Color::srgb(0x9BA0A8)
}
pub fn accent() -> Color {
    Color::srgb(0xF2C230)
}
pub fn warn() -> Color {
    Color::srgb(0xF07A5F)
}

/// Colours offered for drawings: broadcast yellow first.
pub const SWATCHES: [&str; 10] = ["#F2C230", "#FFFFFF", "#FFE14D", "#FF6B6B", "#E5383B", "#4DA3FF", "#3DDC97", "#B388FF", "#FF9F1C", "#111111"];

pub fn rgba(c: football_notes_core::style::Color) -> Color {
    Color::srgba_u8(c.r, c.g, c.b, c.a)
}

pub fn hex(s: &str) -> Color {
    let c: football_notes_core::style::Color = serde_json::from_value(serde_json::json!(s)).unwrap_or(football_notes_core::style::Color::WHITE);
    rgba(c)
}

pub fn kit() -> rune_kit::Kit {
    rune_kit::Kit::neutral(true)
}

pub fn label(s: impl Into<String>) -> El {
    text(s.into()).font(TextStyle::new(13.0, 400.0)).color(text_color())
}

pub fn small(s: impl Into<String>) -> El {
    text(s.into()).font(TextStyle::new(12.0, 400.0)).color(muted())
}

pub fn heading(s: impl Into<String>) -> El {
    text(s.into()).font(TextStyle::new(11.0, 600.0)).color(muted())
}

/// A titled block in a side panel.
pub fn section(key: &str, title: &str, body: impl IntoIterator<Item = El>) -> El {
    col().key(key).gap(8.0).pb(14.0).child(heading(title.to_uppercase())).children(body)
}

/// A label on the left, a control on the right.
pub fn field(key: &str, name: &str, control: El) -> El {
    row().key(key).gap(8.0).center_y().child(small(name).w(72.0)).child(control.grow(1.0).min_w(0.0))
}

/// A small coloured dot.
pub fn dot(c: Color, size: f32) -> El {
    rune::el().size(size, size).radius(size / 2.0).fill(c)
}
