//! The gallery: every picture of the article as a thumbnail in article order, with captions,
//! what each still needs, and gallery-wide actions; and the filmstrip along the editor's
//! bottom edge for moving between pictures.

use rune::{Color, El, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, Kit, TextInput};
use serde_json::{Value, json};

use crate::files;
use crate::state::{Gui, Mode};
use crate::theme::*;

fn badges(e: &Value) -> Vec<(&'static str, Color)> {
    let mut out = Vec::new();
    if e.get("missing").is_some() {
        out.push(("missing file", warn()));
        return out;
    }
    if e["calibrated"] != json!(true) {
        out.push(("no camera", warn()));
    }
    if e["people"] == json!(0) {
        out.push(("no players", muted()));
    }
    if e["annotations"] == json!(0) {
        out.push(("no drawings", muted()));
    }
    if e["unsaved"] == json!(true) {
        out.push(("unsaved", accent()));
    }
    out
}

fn open_entry(g: &mut Gui, id: &str) {
    g.draw_entry(id);
}

fn select_entry(g: &mut Gui, e: &Value) {
    let id = e["id"].as_str().unwrap_or_default().to_string();
    g.caption = TextEdit::new(e["caption"].as_str().unwrap_or_default());
    g.alt = TextEdit::new(e["alt"].as_str().unwrap_or_default());
    g.caption_for = Some(id.clone());
    g.selected_entry = Some(id);
}

fn entry_card(g: &Gui, e: &Value) -> El {
    let id = e["id"].as_str().unwrap_or_default().to_string();
    let selected = g.selected_entry.as_deref() == Some(id.as_str());
    let open = g.entry.as_deref() == Some(id.as_str());
    let thumb = match g.thumbs.get(&id) {
        Some(p) => el().key("thumb").w_full().aspect_ratio(16.0 / 9.0).radius(4.0).fill(bg()).pixels_fit(p, SurfaceFit::Fit),
        None => el().key("thumb").w_full().aspect_ratio(16.0 / 9.0).radius(4.0).fill(bg()).center().child(small("…")),
    };
    let mut tags = row().key("tags").gap(4.0).flex_wrap();
    for (i, (t, c)) in badges(e).into_iter().enumerate() {
        tags = tags.child(text(t).font(rune::TextStyle::new(11.0, 500.0)).color(c).px(6.0).py(1.0).radius(8.0).border(1.0, Color { a: 0.5, ..c }).key(format!("tag-{i}")));
    }
    let caption = e["caption"].as_str().filter(|c| !c.is_empty()).unwrap_or("No caption yet").to_string();
    let entry = e.clone();
    let id2 = id.clone();
    col()
        .key(format!("entry-{id}"))
        .role("button")
        .label(format!("Picture {}", e["number"]))
        .padding(8.0)
        .gap(6.0)
        .radius(8.0)
        .fill(card())
        .border(if selected { 2.0 } else { 1.0 }, if selected { accent() } else { border() })
        .hover_fill(card_hover())
        .on_press(move |g: &mut Gui| select_entry(g, &entry))
        .on_double_press(move |g: &mut Gui| open_entry(g, &id2))
        .child(thumb)
        .child(
            row()
                .key("title")
                .gap(6.0)
                .center_y()
                .child(text(format!("{}", e["number"])).font(rune::TextStyle::new(13.0, 700.0)).color(accent()))
                .child(label(e["slug"].as_str().unwrap_or_default().to_string()).grow(1.0).min_w(0.0).truncate())
                .child(small(if open { "open" } else { "" })),
        )
        .child(small(caption).wrap().max_lines(2))
        .child(tags)
}

pub fn gallery_view(g: &Gui, k: &Kit) -> El {
    let entries = g.entries();
    let grid = if entries.is_empty() {
        col().key("empty").grow(1.0).center().gap(10.0).child(label("This gallery has no pictures yet.")).child(small("Add images, drop them on the window, or open a video and add moments from it."))
    } else {
        col().key("grid-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).padding(16.0).child(el().key("grid").w_full().auto_fill_columns(280.0).gaps(14.0, 14.0).children(entries.iter().map(|e| entry_card(g, e))))
    };
    row().key("gallery").grow(1.0).min_h(0.0).child(col().key("gallery-main").grow(1.0).min_w(0.0).min_h(0.0).child(gallery_bar(g, k)).child(grid)).child(entry_panel(g, k))
}

fn gallery_bar(g: &Gui, k: &Kit) -> El {
    let n = g.entries().len();
    row()
        .key("gallery-bar")
        .h(44.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], border())
        .child(small(format!("{n} pictures")).w(80.0))
        .child(Button::new("Add images…").on_press(|_: &mut Gui, tx: &mut Tx| files::add_images_dialog(tx)).build(k).key("add-images"))
        .child(Button::new("Add from video…").on_press(|_: &mut Gui, tx: &mut Tx| pick_video(tx)).build(k).key("add-video"))
        .child(el().w(8.0))
        .child(
            Button::new("Find cameras and players")
                .disabled(n == 0)
                .on_press(|g: &mut Gui| g.exec("process_entries", json!({}), Some(Box::new(|g: &mut Gui, _: &Value| g.request_thumbnails()))))
                .help("Calibrates and detects players in every picture that still needs it")
                .build(k)
                .key("process"),
        )
        .child(
            Button::new("Apply house style")
                .disabled(n == 0)
                .on_press(|g: &mut Gui| g.exec("apply_house_style", json!({}), Some(Box::new(|g: &mut Gui, _: &Value| g.request_thumbnails()))))
                .help("Restyles every drawing in every picture with the gallery's house style")
                .build(k)
                .key("apply-house"),
        )
        .child(el().grow(1.0))
        .child(Button::new("Export article").disabled(n == 0).on_press(|g: &mut Gui| g.exec("export_gallery", json!({}), None)).build(k).key("export-gallery"))
        .child(Button::new("+ web pages").disabled(n == 0).on_press(|g: &mut Gui| g.exec("export_gallery", json!({"web": true}), None)).build(k).key("export-gallery-web"))
}

fn pick_video(tx: &mut Tx) {
    tx.open_file(rune::FileDialogOptions::new().filter("Videos", &["mp4", "mkv", "mov", "ts", "webm", "avi", "m4v"]), |g: &mut Gui, r, _: &mut Tx| {
        if let Ok(Some(p)) = r {
            g.mode = Mode::Editor;
            files::open_video(g, p);
        }
    });
}

/// The selected picture: caption, alt text, order, open, remove.
fn entry_panel(g: &Gui, k: &Kit) -> El {
    let entries = g.entries();
    let sel = g.selected_entry.as_ref().and_then(|id| entries.iter().find(|e| e["id"] == json!(id)));
    let mut body = col().key("entry-body").padding(14.0).gap(10.0);
    match sel {
        None => body = body.child(section("s-entry", "Picture", [small("Click a picture to caption it; double-click to draw on it.").wrap()])),
        Some(e) => {
            let id = e["id"].as_str().unwrap_or_default().to_string();
            let number = e["number"].as_u64().unwrap_or(1) as usize;
            let (id_up, id_down, id_open, id_rm) = (id.clone(), id.clone(), id.clone(), id.clone());
            body = body
                .child(section(
                    "s-entry",
                    &format!("Picture {number}"),
                    [
                        small("Caption"),
                        TextInput::new(&g.caption).placeholder("What the reader should see").on_edit(|g: &mut Gui| &mut g.caption).on_submit(save_caption).build(k).key("caption"),
                        small("Alt text"),
                        TextInput::new(&g.alt).placeholder("Describe the picture").on_edit(|g: &mut Gui| &mut g.alt).on_submit(save_caption).build(k).key("alt"),
                        Button::new("Save caption").on_press(|g: &mut Gui, tx: &mut Tx| save_caption(g, tx)).build(k).key("save-caption"),
                    ],
                ))
                .child(section(
                    "s-order",
                    "Order",
                    [row()
                        .key("order-buttons")
                        .gap(6.0)
                        .child(Button::new("Earlier").disabled(number <= 1).on_press(move |g: &mut Gui| g.exec_quiet("move_entry", json!({"id": id_up, "index": number.saturating_sub(2)}))).build(k).key("earlier"))
                        .child(Button::new("Later").disabled(number >= entries.len()).on_press(move |g: &mut Gui| g.exec_quiet("move_entry", json!({"id": id_down, "index": number}))).build(k).key("later"))],
                ))
                .child(section(
                    "s-entry-actions",
                    "Actions",
                    [
                        Button::new("Draw on this picture").on_press(move |g: &mut Gui| open_entry(g, &id_open)).help("Opens it in the editor (or double-click the picture)").build(k).key("open-entry"),
                        Button::new("Remove from gallery")
                            .on_press(move |g: &mut Gui| {
                                g.selected_entry = None;
                                g.exec("remove_entry", json!({"id": id_rm}), None);
                            })
                            .help("The picture's files stay on disk")
                            .build(k)
                            .key("remove-entry"),
                    ],
                ));
        }
    }
    if let Some(house) = g.gallery.as_ref().and_then(|x| x.pointer("/house/styles")).and_then(Value::as_object).filter(|m| !m.is_empty()) {
        let lines: Vec<El> = house.iter().enumerate().map(|(i, (kind, style))| small(format!("{kind}: {}", summarise(style))).wrap().key(format!("house-{i}"))).collect();
        body = body.child(section("s-house", "House style", lines));
    } else {
        body = body.child(section("s-house", "House style", [small("Select a drawing in the editor and use “Use as house style” to set one.").wrap()]));
    }
    col().key("entry-panel").w(300.0).h_full().min_h(0.0).fill(panel()).border_sides([0.0, 0.0, 0.0, 1.0], border()).child(col().key("entry-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(body))
}

fn summarise(style: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(c) = style.get("color").and_then(Value::as_str) {
        parts.push(c.to_string());
    }
    if let Some(w) = style.get("width").and_then(Value::as_f64) {
        parts.push(format!("width {w}"));
    }
    if let Some(f) = style.pointer("/font/family").and_then(Value::as_str) {
        parts.push(f.to_string());
    }
    parts.join(", ")
}

#[cfg(test)]
pub fn save_caption_for_tests(g: &mut Gui, tx: &mut Tx) {
    save_caption(g, tx);
}

fn save_caption(g: &mut Gui, _tx: &mut Tx) {
    let Some(id) = g.caption_for.clone() else { return };
    let (caption, alt) = (g.caption.text.clone(), g.alt.text.clone());
    g.exec_quiet("set_caption", json!({"id": id, "caption": caption, "alt": alt}));
    g.status = "Caption saved (in memory until Save)".into();
}

/// Thumbnails of every picture along the bottom of the editor.
pub fn filmstrip(g: &Gui) -> Option<El> {
    let entries = g.entries();
    if entries.is_empty() {
        return None;
    }
    let mut strip = row().key("strip").gap(8.0).px(10.0).py(8.0);
    if g.video_shown() {
        strip = strip.child(col().key("strip-hint").w(110.0).gap(4.0).py(6.0).child(label("Pictures")).child(small("Click one to draw on it").wrap()));
    } else if g.video.is_some() {
        strip = strip.child(
            col()
                .key("back-to-video")
                .role("button")
                .label("Back to video")
                .size(110.0, 72.0 + 21.0)
                .radius(5.0)
                .fill(card())
                .hover_fill(card_hover())
                .border(1.0, border())
                .center()
                .gap(4.0)
                .on_press(|g: &mut Gui| g.back_to_video())
                .help("The video, where you left it, to add more moments")
                .child(text("◀").font(rune::TextStyle::new(16.0, 600.0)).color(accent()))
                .child(label("Back to video")),
        );
    }
    for e in &entries {
        let id = e["id"].as_str().unwrap_or_default().to_string();
        let open = g.entry.as_deref() == Some(id.as_str());
        let thumb = match g.thumbs.get(&id) {
            Some(p) => el().size(128.0, 72.0).radius(3.0).fill(bg()).pixels_fit(p, SurfaceFit::Fit),
            None => el().size(128.0, 72.0).radius(3.0).fill(bg()),
        };
        let id2 = id.clone();
        strip = strip.child(
            col()
                .key(format!("film-{id}"))
                .role("button")
                .label(format!("Picture {}", e["number"]))
                .gap(3.0)
                .padding(3.0)
                .radius(5.0)
                .border(2.0, if open && !g.video_shown() { accent() } else { Color::TRANSPARENT })
                .on_press(move |g: &mut Gui| open_entry(g, &id2))
                .help(e["caption"].as_str().unwrap_or_default().to_string())
                .child(thumb)
                .child(small(format!("{}. {}", e["number"], e["slug"].as_str().unwrap_or_default())).w(128.0).truncate()),
        );
    }
    Some(row().key("filmstrip").fill(panel()).border_sides([1.0, 0.0, 0.0, 0.0], border()).child(strip.scroll_x().grow(1.0).min_w(0.0)))
}
