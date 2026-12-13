//! SVG layers from the flattened drawings: the same primitives the raster backend paints, in
//! image pixels (`viewBox` = the frame), so a layer scales with the picture. Labels stay text
//! (searchable, selectable) with their measured width pinned, or become glyph outlines.

use std::collections::BTreeSet;
use std::fmt::Write;

use football_notes_core::style::{Color, Font};

use crate::prim::{Group, P, Prim};
use crate::text::Fonts;

/// How text is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextMode {
    /// `<text>` in the label's font: searchable, sharp at any size; the browser draws the glyphs.
    #[default]
    Text,
    /// Glyph outlines as paths: exactly the PNG's letters, not searchable.
    Outlines,
}

/// One font as drawn: family, weight, italic.
pub type FontUse = (String, u16, bool);

/// An SVG document and the fonts its text uses.
pub struct Svg {
    pub markup: String,
    pub fonts: BTreeSet<FontUse>,
    /// Groups left out (text with no font).
    pub skipped: Vec<String>,
}

fn num(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == r.trunc() { format!("{}", r as i64) } else { format!("{r}") }
}

fn hex(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

/// `fill="#…"` plus an opacity when the colour is translucent.
fn paint(attr: &str, c: Color) -> String {
    if c.a == 255 { format!("{attr}=\"{}\"", hex(c)) } else { format!("{attr}=\"{}\" {attr}-opacity=\"{}\"", hex(c), num(c.a as f64 / 255.0)) }
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn path_data(contours: &[Vec<P>], close: bool) -> String {
    let mut d = String::new();
    for c in contours.iter().filter(|c| c.len() >= 2) {
        let _ = write!(d, "M{} {}", num(c[0].x), num(c[0].y));
        for p in &c[1..] {
            let _ = write!(d, "L{} {}", num(p.x), num(p.y));
        }
        if close {
            d.push('Z');
        }
    }
    d
}

/// The CSS family list for a font: the family, then generic fallbacks.
pub fn family_css(f: &Font) -> String {
    format!("'{}', 'Segoe UI', Arial, sans-serif", f.family.replace('\'', ""))
}

struct Writer<'a> {
    out: String,
    defs: String,
    next: usize,
    /// Prefix for ids, so several SVGs can sit inline in one page.
    ns: &'a str,
    fonts: BTreeSet<FontUse>,
    mode: TextMode,
}

impl Writer<'_> {
    fn id(&mut self, kind: &str) -> String {
        self.next += 1;
        format!("{}{kind}{}", self.ns, self.next)
    }

    fn blur(&mut self, sigma: f64) -> String {
        if sigma < 0.5 {
            return String::new();
        }
        let id = self.id("b");
        let _ = write!(self.defs, "<filter id=\"{id}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\"><feGaussianBlur stdDeviation=\"{}\"/></filter>", num(sigma));
        format!(" filter=\"url(#{id})\"")
    }

    fn prim(&mut self, p: &Prim, fonts: &mut Fonts, size: (u32, u32)) -> bool {
        match p {
            Prim::Fill { contours, color, fade, blur } => {
                let d = path_data(contours, true);
                if d.is_empty() {
                    return true;
                }
                let f = self.blur(*blur);
                let fill = match fade {
                    Some([a, b]) => {
                        let id = self.id("g");
                        let _ = write!(
                            self.defs,
                            "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"><stop offset=\"0\" stop-color=\"{}\" stop-opacity=\"0\"/><stop offset=\"1\" stop-color=\"{}\" stop-opacity=\"{}\"/></linearGradient>",
                            num(a.x), num(a.y), num(b.x), num(b.y), hex(*color), hex(*color), num(color.a as f64 / 255.0)
                        );
                        format!("fill=\"url(#{id})\"")
                    }
                    None => paint("fill", *color),
                };
                let _ = write!(self.out, "<path d=\"{d}\" {fill}{f}/>");
            }
            Prim::FillEvenOdd { contours, color, blur } => {
                let d = path_data(contours, true);
                let f = self.blur(*blur);
                let _ = write!(self.out, "<path d=\"{d}\" fill-rule=\"evenodd\" {}{f}/>", paint("fill", *color));
            }
            Prim::Stroke { points, closed, width, color } => {
                let d = path_data(std::slice::from_ref(points), *closed);
                let _ = write!(self.out, "<path d=\"{d}\" fill=\"none\" {} stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>", paint("stroke", *color), num(*width));
            }
            Prim::Text { text, at, font, color, background, padding } => {
                // Same box as the raster backend: centred on `at`, baseline at cap height.
                let Some(shape) = fonts.shape(text, font, font.size) else { return false };
                let content_h = shape.cap_height + shape.descent * 0.75;
                let (w, h) = (shape.advance + 2.0 * padding, content_h + 2.0 * padding);
                let (left, top) = (at.x - w / 2.0, at.y - h / 2.0);
                if let Some(bg) = background {
                    let r = (padding * 0.45).min(w / 2.0).min(h / 2.0);
                    let _ = write!(self.out, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" {}/>", num(left), num(top), num(w), num(h), num(r), paint("fill", *bg));
                }
                let (ox, oy) = (left + padding, top + padding + shape.cap_height);
                match self.mode {
                    TextMode::Outlines => {
                        let contours: Vec<Vec<P>> = shape.contours.iter().map(|c| c.iter().map(|q| P::new(q[0] + ox, q[1] + oy)).collect()).collect();
                        let _ = write!(self.out, "<path d=\"{}\" {}><title>{}</title></path>", path_data(&contours, true), paint("fill", *color), esc(text));
                    }
                    TextMode::Text => {
                        self.fonts.insert((font.family.clone(), font.weight, font.italic));
                        let _ = write!(
                            self.out,
                            "<text x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{}\" font-weight=\"{}\"{} {} textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\" xml:space=\"preserve\">{}</text>",
                            num(ox),
                            num(oy),
                            esc(&family_css(font)),
                            num(font.size),
                            font.weight,
                            if font.italic { " font-style=\"italic\"" } else { "" },
                            paint("fill", *color),
                            num(shape.advance),
                            esc(text)
                        );
                    }
                }
            }
            Prim::Dim { holes, alpha, feather } => {
                let (w, h) = (size.0 as f64, size.1 as f64);
                let mut all = vec![vec![P::new(0.0, 0.0), P::new(w, 0.0), P::new(w, h), P::new(0.0, h)]];
                all.extend(holes.iter().cloned());
                let f = self.blur(*feather);
                let c = Color::rgba(0, 0, 0, (alpha * 255.0).round() as u8);
                let _ = write!(self.out, "<path d=\"{}\" fill-rule=\"evenodd\" {}{f}/>", path_data(&all, true), paint("fill", c));
            }
        }
        true
    }
}

/// An SVG of `groups` over a frame of `size` pixels. `ns` prefixes internal ids (gradients,
/// filters) so several layers can be inlined in one page; `head` goes first inside the `<svg>`
/// (a `<style>` that loads fonts, for a standalone file).
pub fn svg(groups: &[&Group], size: (u32, u32), fonts: &mut Fonts, mode: TextMode, ns: &str, head: &str) -> Svg {
    let mut w = Writer { out: String::new(), defs: String::new(), next: 0, ns, fonts: BTreeSet::new(), mode };
    let mut skipped = Vec::new();
    for g in groups {
        if g.opacity <= 0.0 {
            continue;
        }
        let mark = (w.out.len(), w.defs.len(), w.fonts.clone());
        let opacity = if g.opacity < 0.999 { format!(" opacity=\"{}\"", num(g.opacity)) } else { String::new() };
        let _ = write!(w.out, "<g id=\"{}{}\"{opacity}>", ns, esc(&g.id));
        let ok = g.prims.iter().all(|p| w.prim(p, fonts, size));
        if ok {
            w.out.push_str("</g>");
        } else {
            // Like the PNG: a drawing whose text has no font is left out whole.
            w.out.truncate(mark.0);
            w.defs.truncate(mark.1);
            w.fonts = mark.2;
            skipped.push(g.id.clone());
        }
    }
    let defs = if w.defs.is_empty() { String::new() } else { format!("<defs>{}</defs>", w.defs) };
    let markup = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\">{head}{defs}{}</svg>",
        size.0, size.1, size.0, size.1, w.out
    );
    Svg { markup, fonts: w.fonts, skipped }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(prims: Vec<Prim>) -> Group {
        Group { id: "a1".into(), prims, opacity: 0.5 }
    }

    #[test]
    fn shapes_become_paths() {
        let mut fonts = Fonts::empty();
        let tri = vec![P::new(0.0, 0.0), P::new(10.5, 0.0), P::new(5.0, 8.25)];
        let g = group(vec![
            Prim::Fill { contours: vec![tri.clone()], color: Color::rgba(255, 0, 0, 128), fade: Some([P::new(0.0, 0.0), P::new(10.0, 0.0)]), blur: 2.0 },
            Prim::Stroke { points: tri, closed: false, width: 2.5, color: Color::WHITE },
        ]);
        let s = svg(&[&g], (960, 540), &mut fonts, TextMode::Text, "u-", "");
        assert!(s.markup.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 960 540\""));
        assert!(s.markup.contains("<g id=\"u-a1\" opacity=\"0.5\">"));
        assert!(s.markup.contains("d=\"M0 0L10.5 0L5 8.25Z\" fill=\"url(#u-g2)\" filter=\"url(#u-b1)\""), "{}", s.markup);
        assert!(s.markup.contains("stdDeviation=\"2\""));
        assert!(s.markup.contains("stroke=\"#FFFFFF\" stroke-width=\"2.5\""));
    }

    #[test]
    fn text_needs_a_font() {
        let mut none = Fonts::empty();
        let label = group(vec![Prim::Text { text: "(7) Saka & co".into(), at: P::new(100.0, 50.0), font: Font::default(), color: Color::WHITE, background: None, padding: 0.0 }]);
        let s = svg(&[&label], (960, 540), &mut none, TextMode::Text, "", "");
        assert_eq!(s.skipped, ["a1"], "left out like in the PNG");
        let mut fonts = Fonts::system();
        if !fonts.has_any() {
            return;
        }
        let s = svg(&[&label], (960, 540), &mut fonts, TextMode::Text, "", "");
        assert!(s.markup.contains(">(7) Saka &amp; co</text>"), "{}", s.markup);
        assert!(s.markup.contains("textLength="));
        assert_eq!(s.fonts.len(), 1);
        let s = svg(&[&label], (960, 540), &mut fonts, TextMode::Outlines, "", "");
        assert!(!s.markup.contains("<text") && s.markup.contains("<title>(7) Saka &amp; co</title>"));
        assert!(s.fonts.is_empty());
    }
}
