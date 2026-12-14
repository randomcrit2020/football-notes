//! Gallery commands: many frames worked on together (all the screenshots of an article), with
//! captions, a house style, copying between entries, batch processing and a gallery export.
//!
//! The open entry is the app's current project, so every single-frame command acts on it.
//! Entries that were opened keep their unsaved changes and undo history in memory until
//! `save_gallery`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use football_notes_core::annotation::{Annotation, Hole, Shape, Space};
use football_notes_core::command::{AnnotationUpdate, Command, Session, merge_patch};
use football_notes_core::document::{Document, Media, MediaKind};
use football_notes_core::gallery::{Entry, ExportSettings, GALLERY_EXTENSION, Gallery, GallerySession, ImageFormat};
use football_notes_core::players::{Class, Team};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{ApiError, App, ErrorKind, Output, absolute, failed, invalid};

/// Commands for galleries: sets of frames worked on together.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum GalleryCommand {
    /// Starts a gallery: a folder holding the gallery file, one project per entry (`frames/`)
    /// and the exports. `path` is the folder (or a `.fnotes-gallery.json` file). Nothing is
    /// written until `save_gallery`.
    NewGallery {
        path: String,
        /// Title of the article or piece; default: the folder name.
        #[serde(default)]
        title: Option<String>,
        /// Drop unsaved changes to the open gallery instead of refusing.
        #[serde(default)]
        discard_changes: bool,
    },
    /// Opens a `.fnotes-gallery.json` file (or the gallery file inside a folder).
    OpenGallery {
        path: String,
        #[serde(default)]
        discard_changes: bool,
    },
    /// Writes the gallery file and every entry with unsaved changes.
    SaveGallery,
    /// The gallery: title, entries in order (caption, alt text, slug, whether calibrated, people
    /// found, drawings, unsaved changes, which one is open), house style and export settings.
    GalleryInfo,
    /// Changes the title and/or export settings (a partial object, e.g.
    /// `{"format": "jpeg", "max_width": 1600}`).
    UpdateGallery {
        #[serde(default)]
        title: Option<String>,
        /// Partial export settings: `format` (png, jpeg, webp), `max_width`, `quality`, `dir`.
        #[serde(default)]
        export: Option<Value>,
    },
    /// Adds a frame to the gallery from exactly one of: an image file, an existing project, or a
    /// video and a time (the frame is grabbed into the gallery's `frames/` folder). By default it
    /// finds the camera and opens the new entry. Returns a preview.
    AddEntry {
        #[serde(default)]
        image: Option<String>,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        video: Option<String>,
        /// Seconds into the video.
        #[serde(default)]
        time: Option<f64>,
        #[serde(default)]
        caption: String,
        #[serde(default)]
        alt: String,
        /// File name stem for exports; default from the file name.
        #[serde(default)]
        slug: Option<String>,
        /// Position (0 is first); default: at the end.
        #[serde(default)]
        index: Option<usize>,
        #[serde(default = "yes")]
        calibrate: bool,
        #[serde(default)]
        detect_players: bool,
        /// Make the new entry the current project.
        #[serde(default = "yes")]
        open: bool,
    },
    /// Removes an entry from the gallery (its files stay on disk).
    RemoveEntry { id: String },
    /// Moves an entry to a new position (0 is first).
    MoveEntry { id: String, index: usize },
    /// Sets an entry's caption, alt text and/or slug.
    SetCaption {
        id: String,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        alt: Option<String>,
        #[serde(default)]
        slug: Option<String>,
    },
    /// Makes an entry the current project (every drawing command then acts on it). Returns a
    /// preview with the players' ids.
    OpenEntry {
        id: String,
        /// Drop unsaved changes to a current project that is not part of the gallery.
        #[serde(default)]
        discard_changes: bool,
    },
    /// Sets the house style: per drawing type (`arrow`, `ellipse`, `label`, …, or `all`), a
    /// partial style that new drawings in every entry start from; a null type removes it. Also
    /// the theme and the teams (kit colours) for entries without their own.
    SetHouseStyle {
        #[serde(default)]
        styles: Option<BTreeMap<String, Value>>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        teams: Option<Vec<Team>>,
        /// What player labels say in entries without a template of their own, e.g.
        /// `({shirtNumber}) {matchName}`; `""` goes back to the default. Rewrites those labels.
        #[serde(default)]
        label_template: Option<String>,
    },
    /// Restyles existing drawings with the house style. Empty lists mean every entry and every
    /// drawing type. One undo step per entry.
    ApplyHouseStyle {
        #[serde(default)]
        entries: Vec<String>,
        #[serde(default)]
        types: Vec<String>,
    },
    /// Copies drawings from one entry to others. Pitch drawings land on the same spot of the
    /// pitch (right for frames of the same match); screen drawings are scaled to the target
    /// frame's size.
    CopyAnnotations {
        from: String,
        /// Drawing ids to copy; empty: all.
        #[serde(default)]
        ids: Vec<String>,
        to: Vec<String>,
    },
    /// Finds the camera and/or the players in many entries (empty `entries`: all). Entries that
    /// already have them are skipped unless `redo`.
    ProcessEntries {
        #[serde(default)]
        entries: Vec<String>,
        #[serde(default = "yes")]
        calibrate: bool,
        #[serde(default = "yes")]
        detect_players: bool,
        #[serde(default)]
        redo: bool,
    },
    /// Renders every entry (or `entries`) into the export folder as `01-<slug>.<ext>`, … in
    /// gallery order, plus `article.md`, `article.html` (figures with alt text and captions)
    /// and `contact-sheet.png`. Unchanged files are not rewritten.
    ExportGallery {
        #[serde(default)]
        entries: Vec<String>,
        /// Overrides the gallery's export settings for this run.
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        format: Option<ImageFormat>,
        #[serde(default)]
        max_width: Option<u32>,
        /// Also write each entry's web page under `web/` and `article-web.html` with live layers.
        #[serde(default)]
        web: Option<bool>,
    },
    /// Undoes the last gallery edit (order, captions, entries, house style).
    UndoGallery,
    /// Redoes the last undone gallery edit.
    RedoGallery,
}

fn yes() -> bool {
    true
}

/// An entry's document while another entry is open.
#[derive(Clone)]
pub(crate) struct Parked {
    pub session: Session,
    pub saved: Option<Document>,
}

#[derive(Clone)]
pub(crate) struct GalleryState {
    pub path: PathBuf,
    pub session: GallerySession,
    pub saved: Option<Gallery>,
    pub parked: HashMap<PathBuf, Parked>,
}

impl GalleryState {
    pub(crate) fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    pub(crate) fn resolve(&self, stored: &str) -> PathBuf {
        let p = Path::new(stored);
        if p.is_absolute() { p.to_path_buf() } else { absolute(&self.dir().join(p)) }
    }

    /// Relative to the gallery folder when inside it, else absolute.
    fn store(&self, path: &Path) -> String {
        match path.strip_prefix(self.dir()) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => path.display().to_string(),
        }
    }

    fn entry_path(&self, id: &str) -> Result<PathBuf, ApiError> {
        let e = self.session.gallery.entry(id).ok_or_else(|| ApiError::new(ErrorKind::NotFound, format!("no entry {id:?}")))?;
        Ok(self.resolve(&e.project))
    }

    pub(crate) fn ids(&self, wanted: &[String]) -> Result<Vec<String>, ApiError> {
        let all: Vec<String> = self.session.gallery.entries.iter().map(|e| e.id.clone()).collect();
        if wanted.is_empty() {
            return Ok(all);
        }
        for w in wanted {
            if !all.contains(w) {
                return Err(ApiError::new(ErrorKind::NotFound, format!("no entry {w:?}")));
            }
        }
        // Keep gallery order.
        Ok(all.into_iter().filter(|id| wanted.contains(id)).collect())
    }
}

/// `target` relative to the folder `from` (both absolute), e.g. `../frame.png`; none across drives.
fn relative_path(target: &Path, from: &Path) -> Option<PathBuf> {
    let t: Vec<_> = target.components().collect();
    let f: Vec<_> = from.components().collect();
    if t.first() != f.first() {
        return None;
    }
    let common = t.iter().zip(&f).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    Some(out)
}

fn gallery_file(path: &Path) -> PathBuf {
    if path.to_string_lossy().ends_with(GALLERY_EXTENSION) {
        return path.to_path_buf();
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("gallery");
    path.join(format!("{name}.{GALLERY_EXTENSION}"))
}

fn not_open() -> ApiError {
    ApiError::new(ErrorKind::Invalid, "no gallery is open: new_gallery or open_gallery first")
}

impl App {
    pub(crate) fn gal(&self) -> Result<&GalleryState, ApiError> {
        self.gallery.as_ref().ok_or_else(not_open)
    }

    pub(crate) fn gal_mut(&mut self) -> Result<&mut GalleryState, ApiError> {
        self.gallery.as_mut().ok_or_else(not_open)
    }

    /// Teams from the house style, for entries that have none.
    pub(crate) fn house_teams(&self) -> Vec<Team> {
        self.gallery.as_ref().map(|g| g.session.gallery.house.teams.clone()).unwrap_or_default()
    }

    /// For `add_annotation` in a gallery entry: the house style for the drawing's type, under
    /// whatever style the caller gave.
    pub(crate) fn apply_house_defaults(&self, args: &mut serde_json::Map<String, Value>) {
        let Some(g) = &self.gallery else { return };
        if self.current_entry().is_none() {
            return;
        }
        let Some(Value::Object(ann)) = args.get_mut("annotation") else { return };
        let kind = ann.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
        let mut style = g.session.gallery.house.patch_for(&kind);
        if style.as_object().is_some_and(|m| m.is_empty()) {
            return;
        }
        if let Some(given) = ann.get("style") {
            merge_patch(&mut style, given);
        }
        ann.insert("style".into(), style);
    }

    /// The id of the gallery entry that is the current project, if any.
    pub(crate) fn current_entry(&self) -> Option<String> {
        let g = self.gallery.as_ref()?;
        let current = self.project.as_ref()?;
        g.session.gallery.entries.iter().find(|e| &g.resolve(&e.project) == current).map(|e| e.id.clone())
    }

    /// Before another project becomes current: a gallery entry is parked (kept in memory);
    /// anything else must have no unsaved changes, unless `discard`.
    pub(crate) fn leave_current(&mut self, discard: bool) -> Result<(), ApiError> {
        if self.current_entry().is_some() {
            let path = self.project.take().expect("an entry has a path");
            let session = std::mem::take(&mut self.session);
            let saved = self.saved.take();
            self.gallery.as_mut().expect("entry implies gallery").parked.insert(path, Parked { session, saved });
            self.saved = Some(Document::default());
            return Ok(());
        }
        self.check_unsaved(discard)
    }

    /// Makes the project at `path` current: from memory if it was parked, else from disk.
    pub(crate) fn switch_to(&mut self, path: &Path, discard: bool) -> Result<(), ApiError> {
        if self.project.as_deref() == Some(path) {
            return Ok(());
        }
        self.leave_current(discard)?;
        let parked = self.gallery.as_mut().and_then(|g| g.parked.remove(path));
        match parked {
            Some(p) => {
                self.session = p.session;
                self.saved = p.saved;
                self.project = Some(path.to_path_buf());
            }
            None => self.open(path)?,
        }
        Ok(())
    }

    /// Runs `f` with each entry in turn as the current project, then returns to what was open
    /// before: the entry, or a picture that isn't one of them, which is set aside as it is (its
    /// unsaved changes and undo history too) and comes back afterwards.
    pub(crate) fn for_entries<T>(&mut self, ids: &[String], mut f: impl FnMut(&mut App, &str) -> T) -> Result<Vec<(String, T)>, ApiError> {
        let back = self.project.clone().filter(|_| self.current_entry().is_some());
        let outside = (self.current_entry().is_none() && (self.project.is_some() || self.unsaved()))
            .then(|| (self.project.take(), std::mem::take(&mut self.session), self.saved.replace(Document::default())));
        let mut out = Vec::new();
        let mut run = |app: &mut App| -> Result<(), ApiError> {
            for id in ids {
                let path = app.gal()?.entry_path(id)?;
                app.switch_to(&path, false)?;
                out.push((id.clone(), f(app, id)));
            }
            Ok(())
        };
        let ran = run(self);
        if let Some((project, session, saved)) = outside {
            // Park the last entry, then put the picture back.
            self.leave_current(false)?;
            (self.project, self.session, self.saved) = (project, session, saved);
        } else if let Some(p) = back {
            self.switch_to(&p, false)?;
        }
        ran.map(|_| out)
    }

    fn gallery_unsaved(&self) -> bool {
        let Some(g) = &self.gallery else { return false };
        g.saved.as_ref() != Some(&g.session.gallery) || g.parked.values().any(|p| p.saved.as_ref() != Some(&p.session.doc)) || (self.current_entry().is_some() && self.unsaved())
    }

    fn close_gallery(&mut self, discard: bool) -> Result<(), ApiError> {
        if self.gallery_unsaved() && !discard {
            return Err(ApiError::new(ErrorKind::Conflict, "the open gallery has unsaved changes: save_gallery first, or pass discard_changes"));
        }
        // The current entry, if any, stays open as a plain project (still marked unsaved if it
        // was); the other opened entries are dropped.
        self.gallery = None;
        Ok(())
    }

    pub(crate) fn run_gallery(&mut self, cmd: GalleryCommand) -> Result<Output, ApiError> {
        let plain = |value: Value| Ok(Output { value, image: None });
        match cmd {
            GalleryCommand::NewGallery { path, title, discard_changes } => {
                let file = gallery_file(&absolute(Path::new(&path)));
                if file.exists() {
                    return Err(ApiError::new(ErrorKind::Conflict, format!("{} already exists: use open_gallery", file.display())));
                }
                self.close_gallery(discard_changes)?;
                let folder_name = file.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("Gallery").to_string();
                let gallery = Gallery { title: title.unwrap_or(folder_name), ..Gallery::default() };
                self.gallery = Some(GalleryState { path: file.clone(), session: GallerySession::new(gallery), saved: None, parked: HashMap::new() });
                plain(json!({"gallery": file.display().to_string(), "note": "nothing is written until save_gallery"}))
            }
            GalleryCommand::OpenGallery { path, discard_changes } => {
                let p = absolute(Path::new(&path));
                let file = if p.is_dir() { gallery_file(&p) } else { p };
                let gallery = Gallery::load(&file).map_err(|e| ApiError::new(ErrorKind::NotFound, e.to_string()))?;
                self.close_gallery(discard_changes)?;
                self.gallery = Some(GalleryState { path: file, session: GallerySession::new(gallery.clone()), saved: Some(gallery), parked: HashMap::new() });
                plain(self.gallery_info()?)
            }
            GalleryCommand::SaveGallery => {
                let current_is_entry = self.current_entry().is_some();
                let g = self.gal_mut()?;
                std::fs::create_dir_all(g.dir()).map_err(failed)?;
                g.session.gallery.save(&g.path).map_err(|e| failed(format!("writing {}: {e}", g.path.display())))?;
                g.saved = Some(g.session.gallery.clone());
                let mut written = 0;
                for (path, p) in g.parked.iter_mut() {
                    if p.saved.as_ref() != Some(&p.session.doc) {
                        if let Some(dir) = path.parent() {
                            std::fs::create_dir_all(dir).map_err(failed)?;
                        }
                        p.session.doc.save(path).map_err(|e| failed(format!("writing {}: {e}", path.display())))?;
                        p.saved = Some(p.session.doc.clone());
                        written += 1;
                    }
                }
                let file = g.path.display().to_string();
                if current_is_entry && self.unsaved() {
                    let path = self.project.clone().expect("entry has a path");
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir).map_err(failed)?;
                    }
                    self.save(Some(&path))?;
                    written += 1;
                }
                plain(json!({"saved": file, "entries_written": written}))
            }
            GalleryCommand::GalleryInfo => plain(self.gallery_info()?),
            GalleryCommand::UpdateGallery { title, export } => {
                self.gal_mut()?.session.edit(|g| {
                    if let Some(t) = title {
                        g.title = t;
                    }
                    if let Some(patch) = export {
                        let mut v = serde_json::to_value(&g.export).expect("serialises");
                        merge_patch(&mut v, &patch);
                        g.export = serde_json::from_value::<ExportSettings>(v).map_err(|e| football_notes_core::CommandError::Invalid(format!("export settings: {e}")))?;
                        if !(1..=100).contains(&g.export.quality) {
                            return Err(football_notes_core::CommandError::Invalid("quality must be 1–100".into()));
                        }
                    }
                    Ok(())
                })?;
                plain(json!({"title": self.gal()?.session.gallery.title, "export": self.gal()?.session.gallery.export}))
            }
            GalleryCommand::AddEntry { image, project, video, time, caption, alt, slug, index, calibrate, detect_players, open } => {
                self.add_entry(image, project, video, time, caption, alt, slug, index, calibrate, detect_players, open)
            }
            GalleryCommand::RemoveEntry { id } => {
                if self.current_entry().as_deref() == Some(id.as_str()) {
                    // It stays open as a plain project.
                    self.leave_current(true)?;
                    let path = self.gal()?.entry_path(&id)?;
                    let p = self.gal_mut()?.parked.remove(&path).expect("just parked");
                    self.session = p.session;
                    self.saved = p.saved;
                    self.project = Some(path);
                }
                self.gal_mut()?.session.edit(|g| {
                    let i = g.index_of(&id)?;
                    g.entries.remove(i);
                    Ok(())
                })?;
                plain(json!({"removed": id, "note": "the entry's files are kept"}))
            }
            GalleryCommand::MoveEntry { id, index } => {
                self.gal_mut()?.session.edit(|g| {
                    let i = g.index_of(&id)?;
                    let e = g.entries.remove(i);
                    let index = index.min(g.entries.len());
                    g.entries.insert(index, e);
                    Ok(())
                })?;
                plain(json!({"order": self.gal()?.session.gallery.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>()}))
            }
            GalleryCommand::SetCaption { id, caption, alt, slug } => {
                let entry = self.gal_mut()?.session.edit(|g| {
                    let i = g.index_of(&id)?;
                    if let Some(s) = slug {
                        let unique = g.unique_slug(&s, Some(&id));
                        g.entries[i].slug = unique;
                    }
                    let e = &mut g.entries[i];
                    if let Some(c) = caption {
                        e.caption = c;
                    }
                    if let Some(a) = alt {
                        e.alt = a;
                    }
                    Ok(e.clone())
                })?;
                plain(serde_json::to_value(entry).map_err(failed)?)
            }
            GalleryCommand::OpenEntry { id, discard_changes } => {
                let path = self.gal()?.entry_path(&id)?;
                self.switch_to(&path, discard_changes)?;
                let mut value = self.info();
                value["entry"] = json!(id);
                let image = if self.config.preview_width > 0 { self.preview(None, true).ok() } else { None };
                Ok(Output { value, image })
            }
            GalleryCommand::SetHouseStyle { styles, theme, teams, label_template } => {
                let template_changed = label_template.is_some();
                let house = self.gal_mut()?.session.edit(|g| {
                    if let Some(styles) = styles {
                        for (k, v) in styles {
                            if v.is_null() {
                                g.house.styles.remove(&k);
                            } else {
                                let slot = g.house.styles.entry(k).or_insert_with(|| json!({}));
                                merge_patch(slot, &v);
                            }
                        }
                    }
                    if let Some(t) = theme {
                        g.house.theme = Some(t);
                    }
                    if let Some(t) = teams {
                        g.house.teams = t;
                    }
                    if let Some(t) = label_template {
                        g.house.label_template = Some(t).filter(|t| !t.trim().is_empty());
                    }
                    g.house.validate()?;
                    Ok(g.house.clone())
                })?;
                if template_changed {
                    // Rewrite the player labels of entries that follow the gallery's template.
                    let ids: Vec<String> = self.gal()?.session.gallery.entries.iter().map(|e| e.id.clone()).collect();
                    let default = house.label_template.clone();
                    self.for_entries(&ids, |app, _| {
                        let own = app.session.doc.label_template.clone();
                        if own.is_none() && app.session.doc.fixture.is_some() {
                            let _ = app.session.dispatch(Command::SetLabelTemplate { template: None, default: default.clone() });
                        }
                    })?;
                }
                plain(serde_json::to_value(house).map_err(failed)?)
            }
            GalleryCommand::ApplyHouseStyle { entries, types } => {
                let ids = self.gal()?.ids(&entries)?;
                let house = self.gal()?.session.gallery.house.clone();
                let results = self.for_entries(&ids, |app, _| {
                    let updates: Vec<AnnotationUpdate> = app
                        .session
                        .doc
                        .annotations
                        .iter()
                        .filter(|a| types.is_empty() || types.iter().any(|t| t == a.shape.type_name()))
                        .filter_map(|a| {
                            let patch = house.patch_for(a.shape.type_name());
                            (!patch.as_object().is_some_and(|m| m.is_empty())).then(|| AnnotationUpdate { id: a.id.clone(), patch: json!({ "style": patch }) })
                        })
                        .collect();
                    let n = updates.len();
                    if n > 0 {
                        app.session.dispatch(Command::UpdateAnnotations { updates }).map(|_| n).map_err(ApiError::from)
                    } else {
                        Ok(0)
                    }
                })?;
                let mut restyled = serde_json::Map::new();
                for (id, r) in results {
                    restyled.insert(id, r.map(|n| json!(n)).unwrap_or_else(|e| json!({"error": e.message})));
                }
                plain(json!({ "restyled": restyled }))
            }
            GalleryCommand::CopyAnnotations { from, ids, to } => self.copy_annotations(&from, &ids, &to),
            GalleryCommand::ProcessEntries { entries, calibrate, detect_players, redo } => {
                let ids = self.gal()?.ids(&entries)?;
                let width = std::mem::replace(&mut self.config.preview_width, 0);
                let results = self.for_entries(&ids, |app, _| {
                    let mut r = json!({});
                    if calibrate && (redo || app.session.doc.calibration.is_none()) {
                        match app.calibrate(true) {
                            Ok(out) => r["calibration"] = json!({"rms_error": out.value["rms_error"]}),
                            Err(e) => r["calibration"] = json!({"error": e.message}),
                        }
                    }
                    if detect_players && (redo || app.session.doc.detections.is_empty()) {
                        match app.detect_players(true) {
                            Ok(out) => r["players"] = json!({"people": out.value["people"], "ball": out.value["ball"], "teams": out.value["teams"]}),
                            Err(e) => r["players"] = json!({"error": e.message}),
                        }
                    }
                    r["calibrated"] = json!(app.session.doc.calibration.is_some());
                    r["people"] = json!(app.session.doc.detections.iter().filter(|d| d.class == Class::Person).count());
                    r
                });
                self.config.preview_width = width;
                let mut out = serde_json::Map::new();
                for (id, r) in results? {
                    out.insert(id, r);
                }
                plain(json!({ "entries": out }))
            }
            GalleryCommand::ExportGallery { entries, dir, format, max_width, web } => crate::export::export_gallery(self, &entries, dir, format, max_width, web),
            GalleryCommand::UndoGallery | GalleryCommand::RedoGallery => {
                let undo = matches!(cmd, GalleryCommand::UndoGallery);
                let g = self.gal_mut()?;
                let changed = g.session.step(undo);
                plain(json!({"changed": changed, "can_undo": g.session.can_undo(), "can_redo": g.session.can_redo()}))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_entry(
        &mut self,
        image: Option<String>,
        project: Option<String>,
        video: Option<String>,
        time: Option<f64>,
        caption: String,
        alt: String,
        slug: Option<String>,
        index: Option<usize>,
        calibrate: bool,
        detect: bool,
        open: bool,
    ) -> Result<Output, ApiError> {
        let back = self.project.clone().filter(|_| self.current_entry().is_some());
        let g = self.gal()?;
        let dir = g.dir();
        let sources = [image.is_some(), project.is_some(), video.is_some()].iter().filter(|b| **b).count();
        if sources != 1 {
            return Err(ApiError::new(ErrorKind::BadArguments, "give exactly one of image, project, or video (with time)"));
        }
        let stem = |p: &str| Path::new(p).file_stem().and_then(|s| s.to_str()).unwrap_or("frame").trim_end_matches(".fnotes").to_string();
        let base = match (&slug, &image, &project, &video) {
            (Some(s), ..) => s.clone(),
            (_, Some(i), ..) => stem(i),
            (_, _, Some(p), _) => stem(p),
            (_, _, _, Some(v)) => format!("{}-{}s", stem(v), time.unwrap_or(0.0).round() as i64),
            _ => unreachable!(),
        };
        let slug = g.session.gallery.unique_slug(&base, None);
        // A project file name not taken on disk or by another entry.
        let project_path = |slug: &str| {
            let taken = |p: &Path| p.exists() || g.session.gallery.entries.iter().any(|e| g.resolve(&e.project) == p);
            let first = dir.join("frames").join(format!("{slug}.fnotes.json"));
            if !taken(&first) {
                return first;
            }
            (2..).map(|n| dir.join("frames").join(format!("{slug}-{n}.fnotes.json"))).find(|p| !taken(p)).expect("unbounded")
        };

        let path = if let Some(p) = &project {
            let p = absolute(Path::new(p));
            if g.session.gallery.entries.iter().any(|e| g.resolve(&e.project) == p) {
                return Err(ApiError::new(ErrorKind::Conflict, format!("{} is already in the gallery", p.display())));
            }
            self.switch_to(&p, false)?;
            p
        } else {
            let (image_path, source) = match (&image, &video) {
                (Some(i), _) => (absolute(Path::new(i)), None),
                (_, Some(v)) => {
                    let v = absolute(Path::new(v));
                    let t = time.ok_or_else(|| ApiError::new(ErrorKind::BadArguments, "a video needs a time (seconds)"))?;
                    let out = dir.join("frames").join(format!("{slug}.png"));
                    football_notes_media::grab_frame(&v, t, &out).map_err(|e| invalid(e.to_string()))?;
                    (out, Some(v))
                }
                _ => unreachable!(),
            };
            image::image_dimensions(&image_path).map_err(|e| ApiError::new(ErrorKind::NotFound, format!("{}: {e}", image_path.display())))?;
            let path = project_path(&slug);
            let frames = path.parent().expect("has a folder").to_path_buf();
            // Inside the gallery folder: relative, so the folder can move. Outside: absolute.
            let media_path = if image_path.starts_with(&dir) { relative_path(&image_path, &frames).unwrap_or(image_path.clone()) } else { image_path.clone() };
            let theme = g.session.gallery.house.theme.clone();
            let fixture = g.session.gallery.house.fixture.clone();
            let mut doc = Document {
                media: Some(Media {
                    path: media_path.to_string_lossy().replace('\\', "/"),
                    kind: MediaKind::Image,
                    frame_time: source.as_ref().and(time),
                    source: source.map(|s| s.display().to_string()),
                }),
                fixture,
                ..Document::default()
            };
            if let Some(t) = theme {
                doc.theme = t;
            }
            self.leave_current(false)?;
            self.session = Session::new(doc);
            self.saved = None;
            self.project = Some(path.clone());
            path
        };

        let stored = self.gal()?.store(&path);
        let entry = Entry { id: String::new(), project: stored, slug, caption, alt };
        let entry = self.gal_mut()?.session.edit(|g| {
            let mut e = entry;
            e.id = g.fresh_id();
            let i = index.unwrap_or(g.entries.len()).min(g.entries.len());
            g.entries.insert(i, e.clone());
            Ok(e)
        })?;
        let position = self.gal()?.session.gallery.index_of(&entry.id)?;
        let mut value = json!({"id": entry.id, "slug": entry.slug, "project": path.display().to_string(), "position": position});
        let mut image = None;
        if calibrate && self.session.doc.calibration.is_none() {
            match self.calibrate(true) {
                Ok(out) => {
                    value["calibration"] = json!({"rms_error": out.value["rms_error"]});
                    image = out.image;
                }
                Err(e) => value["calibration"] = json!({"error": e.message}),
            }
        }
        if detect {
            match self.detect_players(true) {
                Ok(out) => {
                    value["players"] = out.value;
                    image = out.image;
                }
                Err(e) => value["players"] = json!({"error": e.message}),
            }
        }
        if image.is_none() && self.config.preview_width > 0 {
            image = self.preview(None, true).ok();
        }
        if !open && let Some(p) = back {
            self.switch_to(&p, false)?;
        }
        Ok(Output { value, image })
    }

    fn copy_annotations(&mut self, from: &str, ids: &[String], to: &[String]) -> Result<Output, ApiError> {
        if to.is_empty() {
            return Err(ApiError::new(ErrorKind::BadArguments, "`to` needs at least one entry"));
        }
        let targets = self.gal()?.ids(to)?;
        let source = self.for_entries(&[from.to_string()], |app, _| {
            let size = app.session.doc.calibration.as_ref().map(|c| c.image_size[0]);
            let anns: Vec<Annotation> = app.session.doc.annotations.iter().filter(|a| ids.is_empty() || ids.contains(&a.id)).cloned().collect();
            (anns, size)
        })?;
        let (anns, src_width) = source.into_iter().next().expect("one entry").1;
        if anns.is_empty() {
            return Err(ApiError::new(ErrorKind::NotFound, "nothing to copy"));
        }
        let results = self.for_entries(&targets, |app, id| {
            if id == from {
                return Err(invalid("cannot copy an entry onto itself"));
            }
            let width = app.session.doc.calibration.as_ref().map(|c| c.image_size[0]);
            let k = match (src_width, width) {
                (Some(a), Some(b)) if a > 0 => b as f64 / a as f64,
                _ => 1.0,
            };
            let mut added = Vec::new();
            for a in &anns {
                let mut a = a.clone();
                if a.space == Space::Screen && (k - 1.0).abs() > 1e-9 {
                    scale_screen(&mut a, k);
                }
                if app.session.doc.annotation(&a.id).is_some() {
                    a.id.clear();
                }
                match app.session.dispatch(Command::AddAnnotation { annotation: a }) {
                    Ok(football_notes_core::Response::Id { id }) => added.push(id),
                    Ok(_) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(added)
        })?;
        let mut out = serde_json::Map::new();
        for (id, r) in results {
            out.insert(id, r.map(|v| json!(v)).unwrap_or_else(|e| json!({"error": e.message})));
        }
        Ok(Output { value: json!({ "copied": out }), image: None })
    }

    /// A small render of every entry (`width` pixels wide), by entry id, in gallery order. The
    /// entry that was open stays open. Entries that fail to render are left out.
    pub fn entry_thumbnails(&mut self, width: u32) -> Result<Vec<(String, image::RgbaImage)>, ApiError> {
        let ids = self.gal()?.ids(&[])?;
        let out = self.for_entries(&ids, |app, _| -> Result<image::RgbaImage, ApiError> {
            let img = app.render_image()?;
            let h = (img.height() as f64 * width as f64 / img.width().max(1) as f64).round().max(1.0) as u32;
            Ok(image::imageops::resize(&img, width, h, image::imageops::FilterType::Triangle))
        })?;
        Ok(out.into_iter().filter_map(|(id, r)| r.ok().map(|img| (id, img))).collect())
    }

    /// The id of the gallery entry that is the current project, if any.
    pub fn open_entry_id(&self) -> Option<String> {
        self.current_entry()
    }

    fn gallery_info(&self) -> Result<Value, ApiError> {
        let g = self.gal()?;
        let current = self.current_entry();
        let entries: Vec<Value> = g
            .session
            .gallery
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let path = g.resolve(&e.project);
                let (doc, unsaved): (Option<Document>, bool) = if current.as_deref() == Some(e.id.as_str()) {
                    (Some(self.session.doc.clone()), self.unsaved())
                } else if let Some(p) = g.parked.get(&path) {
                    (Some(p.session.doc.clone()), p.saved.as_ref() != Some(&p.session.doc))
                } else {
                    (Document::load(&path).ok(), false)
                };
                let mut v = json!({
                    "number": i + 1,
                    "id": e.id,
                    "slug": e.slug,
                    "caption": e.caption,
                    "alt": e.alt,
                    "project": path.display().to_string(),
                });
                match doc {
                    Some(d) => {
                        v["calibrated"] = json!(d.calibration.is_some());
                        v["people"] = json!(d.detections.iter().filter(|x| x.class == Class::Person).count());
                        v["annotations"] = json!(d.annotations.len());
                        if unsaved {
                            v["unsaved"] = json!(true);
                        }
                    }
                    None => v["missing"] = json!(true),
                }
                if current.as_deref() == Some(e.id.as_str()) {
                    v["open"] = json!(true);
                }
                v
            })
            .collect();
        Ok(json!({
            "gallery": g.path.display().to_string(),
            "title": g.session.gallery.title,
            "entries": entries,
            "house": g.session.gallery.house,
            "export": g.session.gallery.export,
            "unsaved_changes": self.gallery_unsaved(),
            "can_undo": g.session.can_undo(),
            "can_redo": g.session.can_redo(),
        }))
    }
}

/// Scales every pixel coordinate and size of a screen drawing by `k`.
fn scale_screen(a: &mut Annotation, k: f64) {
    let s = |p: &mut [f64; 2]| {
        p[0] *= k;
        p[1] *= k;
    };
    match &mut a.shape {
        Shape::Arrow(x) => {
            s(&mut x.start);
            s(&mut x.end);
            x.controls.iter_mut().for_each(s);
        }
        Shape::Ellipse(x) => {
            s(&mut x.center);
            x.radius *= k;
        }
        Shape::Cone(x) => {
            s(&mut x.apex);
            x.length *= k;
        }
        Shape::Zone(x) => x.points.iter_mut().for_each(s),
        Shape::Link(x) => x.points.iter_mut().for_each(s),
        Shape::Distance(x) => {
            s(&mut x.from);
            s(&mut x.to);
        }
        Shape::Label(x) => {
            s(&mut x.target);
            s(&mut x.offset);
        }
        Shape::Spotlight(x) => {
            for h in &mut x.holes {
                match h {
                    Hole::Circle { center, radius } => {
                        s(center);
                        *radius *= k;
                    }
                    Hole::Polygon { points } => points.iter_mut().for_each(s),
                }
            }
        }
        Shape::Freehand(x) => x.points.iter_mut().for_each(s),
        Shape::Trail(x) => x.points.iter_mut().for_each(s),
    }
    a.style.width *= k;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths() {
        let r = relative_path(Path::new(r"C:\a\gallery\img\x.png"), Path::new(r"C:\a\gallery\frames")).unwrap();
        assert_eq!(r, PathBuf::from(r"..\img\x.png"));
        assert!(relative_path(Path::new(r"D:\x.png"), Path::new(r"C:\a")).is_none());
        assert_eq!(gallery_file(Path::new(r"C:\a\press")), PathBuf::from(r"C:\a\press\press.fnotes-gallery.json"));
    }
}
