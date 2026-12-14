//! football-notes desktop editor.
//!
//! `football-notes-gui [frame | video | project | gallery] [--api PORT] [--models DIR] [--device auto|cuda|directml|cpu]`
//!
//! The editor drives the same `App` the MCP and HTTP servers use: every button and gesture is a
//! command. With `--api PORT` the HTTP API (and MCP at `/mcp`) runs on the open project too, so an
//! agent can work in the open window while you watch.

mod camera_view;
mod clip_view;
mod context_menu;
mod help;
mod edit;
mod files;
mod gallery_view;
mod match_view;
mod models_view;
mod panels;
mod scrub;
mod state;
mod styles;
#[cfg(test)]
mod tests;
mod theme;
mod video;
mod viewport;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use football_notes_api::{App, Config, Shared};
use football_notes_vision::runtime::{self, Provider};
use rune::{AppSpec, ColorScheme, Cx, El, Key, KeyEvent, Tx, col, row};
use rune_kit::Button;

use crate::state::{Gui, Mode};
use crate::theme::*;

struct Startup {
    app: Shared,
    open: Option<PathBuf>,
}

static STARTUP: OnceLock<Mutex<Option<Startup>>> = OnceLock::new();
/// Set when another client (HTTP, MCP) changed the project.
static EXTERNAL: AtomicBool = AtomicBool::new(false);

fn init() -> Gui {
    let startup = STARTUP.get().and_then(|s| s.lock().unwrap().take());
    let (app, open) = match startup {
        Some(s) => (s.app, s.open),
        None => (Arc::new(Mutex::new(App::new(Config { models: PathBuf::from("models"), providers: runtime::default_providers(), preview_width: 0 }))), None),
    };
    let mut g = Gui::new(app, true);
    g.remembered = styles::Remembered::load();
    models_view::on_start(&mut g);
    if let Some(p) = open {
        files::open(&mut g, &p);
    }
    g
}

fn setup(g: &mut Gui, waker: rune::Waker) {
    let w: state::Waker = waker.clone();
    *g.worker.waker.lock().unwrap() = Some(w);
    let seen = g.worker.seen.clone();
    let mut app = g.app.lock().unwrap_or_else(|e| e.into_inner());
    app.set_on_change(move |rev| {
        if rev > seen.load(Ordering::SeqCst) {
            EXTERNAL.store(true, Ordering::SeqCst);
            waker();
        }
    });
}

fn poll(g: &mut Gui, _now: f64, tx: &mut Tx) -> bool {
    if EXTERNAL.swap(false, Ordering::SeqCst) {
        g.worker.submit(state::Job::Refresh);
    }
    let changed = g.drain() | clip_view::tick(g);
    if changed {
        tx.set_title(window_title(g));
    }
    changed
}

/// The tactics board icon (apps/gui/assets) on the window and the taskbar. On Windows it is
/// the executable's own icon resource (build.rs), drawn at each size; elsewhere the 256 px PNG.
fn set_icon() {
    #[cfg(windows)]
    rune::set_app_icon_resource(ICON_RESOURCE);
    #[cfg(not(windows))]
    if let Err(e) = rune::set_app_icon(include_bytes!("../assets/icon.png").as_slice()) {
        eprintln!("icon: {e}");
    }
}

/// The icon's resource id; build.rs gives the .ico the same one.
#[cfg(windows)]
const ICON_RESOURCE: u16 = 1;

fn window_title(g: &Gui) -> String {
    let name = match (&g.gallery, g.info.get("project").and_then(|p| p.as_str())) {
        (Some(gal), _) => gal["title"].as_str().unwrap_or("Gallery").to_string(),
        (None, Some(p)) => std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        _ => return "football-notes".into(),
    };
    format!("{name}{} — football-notes", if g.unsaved() { " •" } else { "" })
}

fn on_key(g: &mut Gui, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if g.name_dialog.is_some() || g.paste.is_some() || g.models.dialog {
        if ev.key == Key::Escape {
            g.name_dialog = None;
            g.paste = None;
            g.models.dialog = false;
            return true;
        }
        return false;
    }
    if video::on_key(g, ev) || clip_view::on_key(g, ev) {
        return true;
    }
    match &ev.key {
        Key::Command('z') if ev.mods.shift => g.exec_quiet("redo", serde_json::Value::Null),
        Key::Command('z') => g.exec_quiet("undo", serde_json::Value::Null),
        Key::Command('y') => g.exec_quiet("redo", serde_json::Value::Null),
        Key::Command('s') => files::save(g),
        Key::Command('o') => files::open_dialog(tx),
        Key::Command('e') => files::export(g, tx),
        Key::Command('c') if ev.mods.shift && g.mode == Mode::Editor && g.selected_annotation().is_some() => styles::copy(g),
        Key::Command('v') if ev.mods.shift && g.mode == Mode::Editor && g.copied_style.is_some() => styles::paste(g),
        Key::Command('c') if g.mode == Mode::Editor && !g.multi.is_empty() => context_menu::many_action(g, "copy"),
        Key::Command('d') if g.mode == Mode::Editor && !g.multi.is_empty() => context_menu::many_action(g, "duplicate"),
        Key::Command('a') if g.mode == Mode::Editor && g.has_picture() => {
            let ids: Vec<String> = g.doc.annotations.iter().filter(|a| !a.hidden).map(|a| a.id.clone()).collect();
            viewport::set_selection(g, ids);
        }
        Key::Command('c') if g.mode == Mode::Editor => match g.selected.clone() {
            Some(id) => context_menu::copy(g, &id),
            None => return false,
        },
        Key::Command('v') if g.mode == Mode::Editor && !g.clipboard.is_empty() && g.has_picture() => context_menu::paste(g, None),
        Key::Command('d') if g.mode == Mode::Editor => match g.selected.clone() {
            Some(id) => context_menu::duplicate(g, &id),
            None => return false,
        },
        Key::Function(1) => g.help_open = !g.help_open,
        Key::Text(t) if t == "?" && !ev.mods.cmd => g.help_open = !g.help_open,
        Key::Command('0') => g.fit_view(),
        Key::Command('1') => g.actual_pixels(),
        Key::Command('=' | '+') => g.zoom_by(1.25, None),
        Key::Command('-') => g.zoom_by(1.0 / 1.25, None),
        Key::Text(t) if !ev.mods.cmd && g.has_picture() && (t == "+" || t == "=") => g.zoom_by(1.25, None),
        Key::Text(t) if !ev.mods.cmd && g.has_picture() && t == "-" => g.zoom_by(1.0 / 1.25, None),
        Key::Text(t) if !ev.mods.cmd && !ev.mods.alt && g.has_picture() && t.eq_ignore_ascii_case("l") => g.view_locked = !g.view_locked,
        Key::Text(t) if !ev.mods.cmd && !ev.mods.alt && g.has_picture() && t.eq_ignore_ascii_case("i") => g.show_ids = !g.show_ids,
        Key::Command('g') if g.gallery.is_some() => {
            g.mode = if g.mode == Mode::Gallery { Mode::Editor } else { Mode::Gallery };
            if g.mode == Mode::Gallery {
                g.request_thumbnails();
            }
        }
        Key::Escape => {
            if g.help_open {
                g.help_open = false;
            } else if g.gesture.is_some() {
                g.cancel();
            } else {
                g.select(None);
                g.selected_player = None;
                g.camera_selected = None;
            }
        }
        Key::Enter => g.finish_points(),
        Key::Delete | Key::Backspace => panels::delete_selected(g),
        Key::Up if g.mode == Mode::Editor && g.has_picture() && g.gesture.is_none() => return panels::step_selection(g, -1),
        Key::Down if g.mode == Mode::Editor && g.has_picture() && g.gesture.is_none() => return panels::step_selection(g, 1),
        Key::PageDown => g.step_entry(1),
        Key::PageUp => g.step_entry(-1),
        Key::Text(t) if !ev.mods.cmd && !ev.mods.alt && g.mode == Mode::Editor && g.has_picture() => {
            let t = t.to_lowercase();
            match edit::Tool::ALL.into_iter().find(|tool| tool.key() == t) {
                Some(tool) => {
                    g.cancel();
                    g.tool = if matches!(tool, edit::Tool::Zone(_)) { edit::Tool::Zone(g.zone_shape) } else { tool };
                }
                None => return false,
            }
        }
        _ => return false,
    }
    true
}

fn welcome(k: &rune_kit::Kit) -> El {
    col()
        .key("welcome")
        .grow(1.0)
        .center()
        .gap(14.0)
        .child(rune::text("football-notes").font(rune::TextStyle::new(26.0, 700.0)).color(text_color()))
        .child(small("Open a broadcast frame, a video, a project or a gallery. You can also drop files here."))
        .child(
            row()
                .key("welcome-actions")
                .gap(8.0)
                .child(Button::new("Open…").on_press(|_: &mut Gui, tx: &mut Tx| files::open_dialog(tx)).build(k).key("welcome-open"))
                .child(Button::new("New gallery…").on_press(|_: &mut Gui, tx: &mut Tx| files::new_gallery_dialog(tx)).build(k).key("welcome-gallery")),
        )
}

fn view(g: &Gui, _cx: &mut Cx<Gui>) -> El {
    let k = kit();
    let body = match g.mode {
        Mode::Gallery if g.gallery.is_some() => gallery_view::gallery_view(g, &k),
        _ => match video::view(g, &k) {
            // A video open: the frame picker takes the middle, the drawing tools step aside.
            Some(picker) => {
                let theatre = g.video.as_ref().is_some_and(|v| v.theatre && !v.parked);
                let centre = col().key("centre").grow(1.0).min_w(0.0).min_h(0.0).child(picker).children(if theatre { None } else { gallery_view::filmstrip(g) });
                row().key("editor").grow(1.0).min_h(0.0).child(centre).children((!theatre).then(|| panels::inspector(g, &k)))
            }
            None => {
                let centre = col()
                    .key("centre")
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .child(if g.has_picture() { viewport::viewport(g) } else { welcome(&k) })
                    .children(clip_view::bar(g, &k))
                    .children(gallery_view::filmstrip(g));
                row().key("editor").grow(1.0).min_h(0.0).child(panels::tools(g)).child(centre).child(panels::inspector(g, &k))
            }
        },
    };
    let root = col()
        .key("root")
        .w_full()
        .h_full()
        .fill(bg())
        .on_drop_files(|g: &mut Gui, paths: &[PathBuf], _: &mut Tx| files::open_many(g, paths))
        .child(panels::top_bar(g, &k))
        .child(body)
        .child(panels::status_bar(g))
        .children(panels::name_dialog(g, &k))
        .children(models_view::dialog(g, &k))
        .children(match_view::paste_dialog(g, &k));
    rune_kit::root(root, Vec::<El>::new())
}

/// Rune's own flags that take a value (debug builds parse them from the command line too).
const RUNE_FLAGS_WITH_VALUE: &[&str] = &["--snap", "--scene", "--size", "--scale", "--script", "--trace", "--video", "--html", "--strip"];

struct Args {
    open: Option<PathBuf>,
    api: Option<u16>,
    models: Option<PathBuf>,
    device: String,
}

fn parse_args() -> Args {
    let mut a = Args { open: None, api: None, models: None, device: "auto".into() };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--api" => a.api = it.next().and_then(|p| p.parse().ok()),
            "--models" => a.models = it.next().map(PathBuf::from),
            "--device" => a.device = it.next().unwrap_or_else(|| "auto".into()),
            f if RUNE_FLAGS_WITH_VALUE.contains(&f) => {
                it.next();
            }
            f if f.starts_with("--") => {}
            p => a.open = Some(PathBuf::from(p)),
        }
    }
    a
}

/// The AI models: `models/` here, next to the program or above it, or where a download put them.
fn find_models() -> PathBuf {
    football_notes_api::fetch::find()
}

fn main() {
    // SAFETY: first thing in main, no other threads yet.
    let cuda = unsafe { runtime::add_local_cuda_to_path(&std::env::current_exe().unwrap_or_default()) };
    if cuda.is_empty() {
        // SAFETY: still single-threaded.
        unsafe { runtime::add_local_cuda_to_path(&std::env::current_dir().unwrap_or_default()) };
    }
    let args = parse_args();
    let providers: &'static [Provider] = match args.device.as_str() {
        "cuda" => &[Provider::Cuda],
        "directml" => &[Provider::DirectMl],
        "cpu" => &[Provider::Cpu],
        _ => runtime::default_providers(),
    };
    let app: Shared = Arc::new(Mutex::new(App::new(Config { models: args.models.unwrap_or_else(find_models), providers, preview_width: 0 })));
    if let Some(port) = args.api {
        let shared = app.clone();
        std::thread::spawn(move || match tokio::runtime::Runtime::new() {
            Ok(rt) => {
                if let Err(e) = rt.block_on(football_notes_api::http::serve(shared, port)) {
                    eprintln!("api: {e}");
                }
            }
            Err(e) => eprintln!("api: {e}"),
        });
        eprintln!("HTTP API on http://127.0.0.1:{port}/api (MCP at /mcp)");
    }
    let _ = STARTUP.set(Mutex::new(Some(Startup { app, open: args.open })));
    set_icon();
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), on_key: Some(on_key), min_size: Some((1000.0, 640.0)), ..AppSpec::new("football-notes", (1440.0, 900.0), init, view) };
    let app = rune::App::new(spec);
    app.handle().set_color_scheme(ColorScheme::Dark);
    app.run();
}
