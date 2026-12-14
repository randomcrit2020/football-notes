//! The command set every front end (GUI, MCP, HTTP, CLI) goes through, with undo/redo.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::annotation::Annotation;
use crate::document::{Calibration, Document, Media, PitchSize, TrackFix};
use crate::players::{Detection, Occlusion, Role, Team};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Adds a drawing on top of the others; an empty id gets a fresh one.
    AddAnnotation { annotation: Annotation },
    /// Applies a JSON merge patch (RFC 7386) to a drawing, e.g. `{"style": {"color": "#FF0000"}}`.
    UpdateAnnotation { id: String, patch: Value },
    /// Applies several merge patches at once, as one undo step.
    UpdateAnnotations { updates: Vec<AnnotationUpdate> },
    /// Replaces a drawing entirely (same id).
    ReplaceAnnotation { annotation: Annotation },
    /// Deletes one drawing.
    DeleteAnnotation { id: String },
    /// Deletes several drawings, as one undo step.
    DeleteAnnotations { ids: Vec<String> },
    /// Joins links into one, as one undo step: the first keeps its id and style and gains the
    /// others' points, each attached by its nearest end (a shared end, such as the same player,
    /// appears once). The others are deleted. Returns the joined link's id.
    JoinLinks { ids: Vec<String> },
    /// In a clip: corrects who is who where the tracking got it wrong (one undo step). A join
    /// also moves the drawings that followed the joined track onto the one it joins.
    FixTrack { fix: TrackFix },
    /// In a clip: takes back correction `index` (0 is the first made).
    RemoveTrackFix { index: usize },
    /// Moves a drawing in the painting order (0 is painted first) within its layer list.
    ReorderAnnotation { id: String, index: usize },
    /// Deletes every drawing.
    ClearAnnotations,
    /// Sets the camera by hand (or removes it with null). `calibrate` finds it automatically.
    SetCalibration { calibration: Option<Calibration> },
    /// Points the project at another frame (or none). Use `new_project` to start from an image.
    SetMedia { media: Option<Media> },
    /// Pitch length and width in metres (default 105 × 68).
    SetPitchSize { pitch: PitchSize },
    /// Name of the drawing theme (default `classic`).
    SetTheme { theme: String },
    /// Replaces all detections (people and ball); empty ids get fresh ones (`p1`, `p2`, …, `ball`).
    /// With `teams`, the teams are replaced first, in the same undo step.
    SetDetections {
        detections: Vec<Detection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        teams: Option<Vec<Team>>,
    },
    /// Replaces the teams and their kit colours.
    SetTeams { teams: Vec<Team> },
    /// Manual fix of a detection's team and/or role. By default it locks the detection so
    /// automatic team assignment leaves it alone; `locked: false` releases it.
    AssignPlayer {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
        #[serde(default = "yes")]
        locked: bool,
        /// Who the detection is: a player id from the match line-ups, or `""` to forget. The
        /// player's team is set too, and no other detection keeps the same player.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roster_id: Option<String>,
    },
    /// Sets the match (teams, kits, line-ups), or removes it with null. Players no longer in the
    /// line-ups are forgotten by detections and labels.
    SetMatch {
        #[serde(rename = "match")]
        fixture: Option<crate::fixture::Match>,
    },
    /// Sets what player labels say, e.g. `({shirtNumber}) {matchName}` (null: the default), and
    /// rewrites the labels that name a line-up player, in the same undo step. `default` is used
    /// when the frame has no template of its own (the gallery's).
    SetLabelTemplate {
        template: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    /// Deletes one detected person or the ball.
    DeleteDetection { id: String },
    /// Deletes every detection.
    ClearDetections,
    /// What hides `under_players` drawings: `auto` (player masks plus grass colour), `players`,
    /// `grass_key` or `none`.
    SetOcclusion { occlusion: Occlusion },
    /// Every drawing, in painting order.
    ListAnnotations,
    /// One drawing by id.
    GetAnnotation { id: String },
    /// Detected people and ball (ids, boxes, foot points in pixels and on the pitch, team,
    /// role) and the teams with their kit colours.
    ListDetections,
    /// The whole project document.
    GetDocument,
    /// Undoes the last change.
    Undo,
    /// Redoes the last undone change.
    Redo,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AnnotationUpdate {
    pub id: String,
    /// JSON merge patch (RFC 7386) for the drawing.
    pub patch: Value,
}

impl Command {
    /// Whether the command can change the document (queries don't).
    pub fn mutates(&self) -> bool {
        !matches!(
            self,
            Command::ListAnnotations | Command::GetAnnotation { .. } | Command::ListDetections | Command::GetDocument | Command::Undo | Command::Redo
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Id { id: String },
    Annotation { annotation: Box<Annotation> },
    Annotations { annotations: Vec<Annotation> },
    Detections { detections: Vec<Detection>, teams: Vec<Team> },
    Document { document: Box<Document> },
    /// Undo/redo: whether anything was there to undo or redo.
    History { changed: bool, can_undo: bool, can_redo: bool },
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("nothing with id {0:?}")]
    NotFound(String),
    #[error("id {0:?} is already used")]
    DuplicateId(String),
    #[error("invalid: {0}")]
    Invalid(String),
}

const HISTORY_LIMIT: usize = 200;

/// A document plus its undo history.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub doc: Document,
    undo: Vec<Document>,
    redo: Vec<Document>,
}

impl Session {
    pub fn new(doc: Document) -> Session {
        Session { doc, undo: Vec::new(), redo: Vec::new() }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn dispatch(&mut self, cmd: Command) -> Result<Response, CommandError> {
        match cmd {
            Command::Undo => return Ok(self.step(true)),
            Command::Redo => return Ok(self.step(false)),
            _ => {}
        }
        if !cmd.mutates() {
            return self.query(cmd);
        }
        let before = self.doc.clone();
        match self.apply(cmd) {
            Ok(resp) => {
                if self.doc != before {
                    self.undo.push(before);
                    if self.undo.len() > HISTORY_LIMIT {
                        self.undo.remove(0);
                    }
                    self.redo.clear();
                }
                Ok(resp)
            }
            Err(e) => {
                self.doc = before;
                Err(e)
            }
        }
    }

    /// Applies several changing commands as one undo step: all of them, or (on the first
    /// error) none.
    pub fn dispatch_all(&mut self, cmds: Vec<Command>) -> Result<Vec<Response>, CommandError> {
        let before = self.doc.clone();
        let mut out = Vec::new();
        for cmd in cmds {
            if matches!(cmd, Command::Undo | Command::Redo) || !cmd.mutates() {
                self.doc = before;
                return Err(CommandError::Invalid("dispatch_all takes changing commands only".into()));
            }
            match self.apply(cmd) {
                Ok(r) => out.push(r),
                Err(e) => {
                    self.doc = before;
                    return Err(e);
                }
            }
        }
        if self.doc != before {
            self.undo.push(before);
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
        Ok(out)
    }

    fn step(&mut self, undo: bool) -> Response {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let changed = match from.pop() {
            Some(doc) => {
                to.push(std::mem::replace(&mut self.doc, doc));
                true
            }
            None => false,
        };
        Response::History { changed, can_undo: self.can_undo(), can_redo: self.can_redo() }
    }

    fn query(&self, cmd: Command) -> Result<Response, CommandError> {
        Ok(match cmd {
            Command::ListAnnotations => Response::Annotations { annotations: self.doc.annotations.clone() },
            Command::GetAnnotation { id } => Response::Annotation { annotation: Box::new(self.find(&id)?.clone()) },
            Command::GetDocument => Response::Document { document: Box::new(self.doc.clone()) },
            Command::ListDetections => Response::Detections { detections: self.doc.detections.clone(), teams: self.doc.teams.clone() },
            _ => unreachable!("not a query"),
        })
    }

    fn find(&self, id: &str) -> Result<&Annotation, CommandError> {
        self.doc.annotation(id).ok_or_else(|| CommandError::NotFound(id.into()))
    }

    fn index_of(&self, id: &str) -> Result<usize, CommandError> {
        self.doc.annotations.iter().position(|a| a.id == id).ok_or_else(|| CommandError::NotFound(id.into()))
    }

    fn check_team(&self, team: Option<&str>) -> Result<(), CommandError> {
        match team {
            Some(t) if !self.doc.teams.iter().any(|x| x.id == t) => Err(CommandError::Invalid(format!("no team with id {t:?}"))),
            _ => Ok(()),
        }
    }

    fn fresh_id(&self, prefix: &str) -> String {
        (1..).map(|n| format!("{prefix}{n}")).find(|id| self.doc.annotation(id).is_none()).expect("ids are unbounded")
    }

    fn patch(&mut self, id: &str, patch: &Value) -> Result<Annotation, CommandError> {
        let i = self.index_of(id)?;
        let mut value = serde_json::to_value(&self.doc.annotations[i]).map_err(|e| CommandError::Invalid(e.to_string()))?;
        merge_patch(&mut value, patch);
        let updated: Annotation = serde_json::from_value(value).map_err(|e| CommandError::Invalid(format!("{id}: {e}")))?;
        if updated.id != id {
            return Err(CommandError::Invalid("the id cannot be changed".into()));
        }
        validate(&updated)?;
        self.doc.annotations[i] = updated.clone();
        Ok(updated)
    }

    fn set_teams(&mut self, teams: Vec<Team>) -> Result<(), CommandError> {
        let ids: std::collections::HashSet<&str> = teams.iter().map(|t| t.id.as_str()).collect();
        if ids.len() != teams.len() || ids.contains("") {
            return Err(CommandError::Invalid("team ids must be unique and not empty".into()));
        }
        // Detections pointing at a team that no longer exists lose their team.
        for d in &mut self.doc.detections {
            if d.team.as_deref().is_some_and(|t| !ids.contains(t)) {
                d.team = None;
            }
        }
        self.doc.teams = teams;
        Ok(())
    }

    fn apply(&mut self, cmd: Command) -> Result<Response, CommandError> {
        match cmd {
            Command::AddAnnotation { mut annotation } => {
                if annotation.id.is_empty() {
                    annotation.id = self.fresh_id(&annotation.shape.type_name()[..1]);
                } else if self.doc.annotation(&annotation.id).is_some() {
                    return Err(CommandError::DuplicateId(annotation.id));
                }
                validate(&annotation)?;
                let id = annotation.id.clone();
                self.doc.annotations.push(annotation);
                Ok(Response::Id { id })
            }
            Command::UpdateAnnotation { id, patch } => {
                let updated = self.patch(&id, &patch)?;
                Ok(Response::Annotation { annotation: Box::new(updated) })
            }
            Command::UpdateAnnotations { updates } => {
                for u in &updates {
                    self.patch(&u.id, &u.patch)?;
                }
                Ok(Response::Ok)
            }
            Command::ReplaceAnnotation { annotation } => {
                let i = self.index_of(&annotation.id)?;
                validate(&annotation)?;
                self.doc.annotations[i] = annotation;
                Ok(Response::Ok)
            }
            Command::DeleteAnnotation { id } => {
                let i = self.index_of(&id)?;
                self.doc.annotations.remove(i);
                Ok(Response::Ok)
            }
            Command::DeleteAnnotations { ids } => {
                for id in &ids {
                    self.index_of(id)?;
                }
                self.doc.annotations.retain(|a| !ids.contains(&a.id));
                Ok(Response::Ok)
            }
            Command::FixTrack { fix } => {
                let Some(clip) = self.doc.clip.as_mut() else { return Err(CommandError::Invalid("fix_track is for clips".into())) };
                let bad = match &fix {
                    TrackFix::Join { track, into } => track == into,
                    TrackFix::Swap { a, b, .. } => a == b,
                    TrackFix::Split { track, new, .. } => track == new,
                };
                if bad {
                    return Err(CommandError::Invalid("a fix needs two different tracks".into()));
                }
                clip.fixes.push(fix.clone());
                if let TrackFix::Join { track, into } = fix {
                    for a in &mut self.doc.annotations {
                        for s in a.follow.iter_mut().chain(a.follow_points.iter_mut().flatten()) {
                            if s.track == track {
                                s.track = into;
                            }
                        }
                    }
                }
                Ok(Response::Ok)
            }
            Command::RemoveTrackFix { index } => {
                let Some(clip) = self.doc.clip.as_mut() else { return Err(CommandError::Invalid("remove_track_fix is for clips".into())) };
                if index >= clip.fixes.len() {
                    return Err(CommandError::Invalid(format!("the clip has {} fixes", clip.fixes.len())));
                }
                clip.fixes.remove(index);
                Ok(Response::Ok)
            }
            Command::JoinLinks { ids } => {
                let joined = self.joined_links(&ids)?;
                let id = joined.id.clone();
                let i = self.index_of(&id)?;
                self.doc.annotations[i] = joined;
                self.doc.annotations.retain(|a| a.id == id || !ids.contains(&a.id));
                Ok(Response::Id { id })
            }
            Command::ReorderAnnotation { id, index } => {
                let i = self.index_of(&id)?;
                let a = self.doc.annotations.remove(i);
                let index = index.min(self.doc.annotations.len());
                self.doc.annotations.insert(index, a);
                Ok(Response::Ok)
            }
            Command::ClearAnnotations => {
                self.doc.annotations.clear();
                Ok(Response::Ok)
            }
            Command::SetCalibration { calibration } => {
                self.doc.calibration = calibration;
                Ok(Response::Ok)
            }
            Command::SetMedia { media } => {
                self.doc.media = media;
                Ok(Response::Ok)
            }
            Command::SetPitchSize { pitch } => {
                if !(pitch.length > 0.0 && pitch.width > 0.0) {
                    return Err(CommandError::Invalid("pitch size must be positive".into()));
                }
                self.doc.pitch = pitch;
                Ok(Response::Ok)
            }
            Command::SetTheme { theme } => {
                self.doc.theme = theme;
                Ok(Response::Ok)
            }
            Command::SetDetections { mut detections, teams } => {
                if let Some(teams) = teams {
                    self.set_teams(teams)?;
                }
                let mut used: std::collections::HashSet<String> = detections.iter().filter(|d| !d.id.is_empty()).map(|d| d.id.clone()).collect();
                if used.len() != detections.iter().filter(|d| !d.id.is_empty()).count() {
                    return Err(CommandError::Invalid("detection ids must be unique".into()));
                }
                let mut n = 0;
                for d in detections.iter_mut().filter(|d| d.id.is_empty()) {
                    let base = if d.class == crate::players::Class::Ball { "ball" } else { "p" };
                    d.id = if base == "ball" && !used.contains("ball") {
                        "ball".into()
                    } else {
                        loop {
                            n += 1;
                            let id = format!("{base}{n}");
                            if !used.contains(&id) {
                                break id;
                            }
                        }
                    };
                    used.insert(d.id.clone());
                }
                for d in &detections {
                    if !d.bbox.iter().chain(&d.foot).all(|v| v.is_finite()) {
                        return Err(CommandError::Invalid(format!("detection {}: coordinates must be finite", d.id)));
                    }
                    self.check_team(d.team.as_deref())?;
                }
                self.doc.detections = detections;
                Ok(Response::Ok)
            }
            Command::SetTeams { teams } => {
                self.set_teams(teams)?;
                Ok(Response::Ok)
            }
            Command::AssignPlayer { id, team, role, locked, roster_id } => {
                self.check_team(team.as_deref())?;
                // A line-up player: their side's team, and only one detection per player.
                let mut player_team = None;
                let mut keeper = false;
                if let Some(r) = roster_id.as_deref().filter(|r| !r.is_empty()) {
                    let fixture = self.doc.fixture.as_ref().ok_or_else(|| CommandError::Invalid("no match is linked to this frame".into()))?;
                    let (t, p) = fixture.player(r).ok_or_else(|| CommandError::NotFound(r.to_string()))?;
                    keeper = p.position == "Goalkeeper";
                    let side = t.side.id().to_string();
                    if self.doc.teams.iter().any(|x| x.id == side) {
                        player_team = Some(side);
                    }
                    for other in self.doc.detections.iter_mut().filter(|d| d.id != id && d.roster_id.as_deref() == Some(r)) {
                        other.roster_id = None;
                    }
                }
                let d = self.doc.detections.iter_mut().find(|d| d.id == id).ok_or_else(|| CommandError::NotFound(id.clone()))?;
                if let Some(r) = roster_id {
                    d.roster_id = (!r.is_empty()).then_some(r);
                }
                if team.is_some() {
                    d.team = team;
                } else if player_team.is_some() {
                    d.team = player_team;
                    d.role = if keeper { Role::Goalkeeper } else { Role::Outfield };
                }
                if let Some(r) = role {
                    d.role = r;
                    if matches!(r, Role::Referee | Role::Other) {
                        d.team = None;
                    }
                }
                d.locked = locked;
                Ok(Response::Ok)
            }
            Command::SetMatch { fixture } => {
                let known = |id: &str| fixture.as_ref().is_some_and(|m| m.player(id).is_some());
                for d in &mut self.doc.detections {
                    if d.roster_id.as_deref().is_some_and(|r| !known(r)) {
                        d.roster_id = None;
                    }
                }
                for a in &mut self.doc.annotations {
                    if let crate::annotation::Shape::Label(l) = &mut a.shape
                        && l.roster_id.as_deref().is_some_and(|r| !known(r))
                    {
                        l.roster_id = None;
                    }
                }
                self.doc.fixture = fixture;
                Ok(Response::Ok)
            }
            Command::SetLabelTemplate { template, default } => {
                self.doc.label_template = template.filter(|t| !t.trim().is_empty());
                let effective = self.doc.label_template.clone().or(default).unwrap_or_else(|| crate::fixture::DEFAULT_LABEL_TEMPLATE.to_string());
                if let Some(m) = &self.doc.fixture {
                    for a in &mut self.doc.annotations {
                        if let crate::annotation::Shape::Label(l) = &mut a.shape
                            && let Some((t, p)) = l.roster_id.as_deref().and_then(|r| m.player(r))
                        {
                            l.text = crate::fixture::label_text(&effective, t, p);
                        }
                    }
                }
                Ok(Response::Ok)
            }
            Command::DeleteDetection { id } => {
                let i = self.doc.detections.iter().position(|d| d.id == id).ok_or_else(|| CommandError::NotFound(id.clone()))?;
                self.doc.detections.remove(i);
                Ok(Response::Ok)
            }
            Command::ClearDetections => {
                self.doc.detections.clear();
                Ok(Response::Ok)
            }
            Command::SetOcclusion { occlusion } => {
                self.doc.occlusion = occlusion;
                Ok(Response::Ok)
            }
            Command::ListAnnotations
            | Command::GetAnnotation { .. }
            | Command::ListDetections
            | Command::GetDocument
            | Command::Undo
            | Command::Redo => {
                unreachable!("handled before apply")
            }
        }
    }
}

/// RFC 7386 JSON merge patch: objects merge recursively, `null` deletes, anything else replaces.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(p) => {
            if !target.is_object() {
                *target = Value::Object(Default::default());
            }
            let t = target.as_object_mut().expect("just made an object");
            for (k, v) in p {
                if v.is_null() {
                    t.remove(k);
                } else {
                    merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
        }
        _ => *target = patch.clone(),
    }
}

impl Session {
    /// The first of `ids` with every other link's points attached, nearest ends first.
    fn joined_links(&self, ids: &[String]) -> Result<Annotation, CommandError> {
        use crate::annotation::Shape;
        if ids.len() < 2 {
            return Err(CommandError::Invalid("join_links needs at least two links".into()));
        }
        let mut links = Vec::new();
        for id in ids {
            let a = &self.doc.annotations[self.index_of(id)?];
            let Shape::Link(l) = &a.shape else { return Err(CommandError::Invalid(format!("{id} is a {}, not a link", a.shape.type_name()))) };
            links.push((a, l.points.clone()));
        }
        let first = links[0].0;
        if links.iter().any(|(a, _)| a.space != first.space) {
            return Err(CommandError::Invalid("links on the pitch and on the screen cannot be joined".into()));
        }
        // Ends closer than this are the same place (the same player's feet, give or take).
        let same = if first.space == crate::annotation::Space::Pitch { 0.75 } else { 12.0 };
        let d = |p: [f64; 2], q: [f64; 2]| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
        let mut chain = links[0].1.clone();
        let mut rest: Vec<Vec<[f64; 2]>> = links[1..].iter().map(|(_, p)| p.clone()).collect();
        while !rest.is_empty() {
            // The link and the pair of ends that are closest: (index, at chain end?, flip it?).
            let (head, tail) = (chain[0], *chain.last().expect("links have points"));
            let mut best = (f64::MAX, 0, true, false);
            for (i, p) in rest.iter().enumerate() {
                let (s, e) = (p[0], *p.last().expect("links have points"));
                for (gap, at_end, flip) in [(d(tail, s), true, false), (d(tail, e), true, true), (d(head, e), false, false), (d(head, s), false, true)] {
                    if gap < best.0 {
                        best = (gap, i, at_end, flip);
                    }
                }
            }
            let (gap, i, at_end, flip) = best;
            let mut p = rest.remove(i);
            if flip {
                p.reverse();
            }
            if at_end {
                if gap <= same {
                    p.remove(0);
                }
                chain.extend(p);
            } else {
                if gap <= same {
                    p.pop();
                }
                p.extend(chain);
                chain = p;
            }
        }
        let mut out = first.clone();
        out.shape = Shape::Link(crate::annotation::Link { points: chain, dashed: matches!(&first.shape, Shape::Link(l) if l.dashed) });
        Ok(out)
    }
}

fn validate(a: &Annotation) -> Result<(), CommandError> {
    use crate::annotation::Shape;
    let finite = |p: &[f64; 2]| p[0].is_finite() && p[1].is_finite();
    let bad = |msg: &str| Err(CommandError::Invalid(format!("{} {}: {msg}", a.shape.type_name(), a.id)));
    let ok_points = |pts: &[[f64; 2]], min: usize| pts.len() >= min && pts.iter().all(finite);
    match &a.shape {
        Shape::Arrow(x) => {
            if !(finite(&x.start) && finite(&x.end) && x.controls.iter().all(finite)) {
                return bad("points must be finite");
            }
            if x.controls.len() > 2 {
                return bad("at most two control points");
            }
        }
        Shape::Ellipse(x) if !(finite(&x.center) && x.radius > 0.0) => return bad("needs a centre and a positive radius"),
        Shape::Cone(x) if !(finite(&x.apex) && x.direction.is_finite() && x.length > 0.0 && x.spread > 0.0 && x.spread < 360.0 && (0.0..=1.0).contains(&x.fade)) => {
            return bad("needs an apex, a direction, a positive length, a spread between 0 and 360 degrees and a fade from 0 to 1");
        }
        Shape::Zone(x) if x.kind == crate::annotation::ZoneKind::Polygon && !ok_points(&x.points, 3) => return bad("needs at least three points"),
        Shape::Zone(x) if x.kind != crate::annotation::ZoneKind::Polygon && !ok_points(&x.points, 2) => return bad("a rectangle or ellipse needs two opposite corners"),
        Shape::Link(x) if !ok_points(&x.points, 2) => return bad("needs at least two points"),
        Shape::Freehand(x) if !ok_points(&x.points, 2) => return bad("needs at least two points"),
        Shape::Spotlight(x) if x.holes.is_empty() => return bad("needs at least one hole"),
        Shape::Trail(_) if a.space != crate::annotation::Space::Pitch => return bad("a trail is painted on the pitch: space must be pitch"),
        Shape::Trail(x) if !(x.tail.is_finite() && x.tail >= 0.0 && x.points.iter().all(finite)) => return bad("tail must be zero or more seconds"),
        _ => {}
    }
    if !(a.style.width.is_finite() && a.style.width >= 0.0) {
        return bad("style width must be zero or positive");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{Arrow, Shape};
    use serde_json::json;

    fn arrow() -> Annotation {
        serde_json::from_value(json!({"type": "arrow", "start": [0, 0], "end": [10, 0]})).unwrap()
    }

    #[test]
    fn add_assigns_ids_and_undo_redo_round_trip() {
        let mut s = Session::default();
        let Response::Id { id } = s.dispatch(Command::AddAnnotation { annotation: arrow() }).unwrap() else { panic!() };
        assert_eq!(id, "a1");
        let Response::Id { id: id2 } = s.dispatch(Command::AddAnnotation { annotation: arrow() }).unwrap() else { panic!() };
        assert_eq!(id2, "a2");
        s.dispatch(Command::DeleteAnnotation { id: "a1".into() }).unwrap();
        assert_eq!(s.doc.annotations.len(), 1);
        s.dispatch(Command::Undo).unwrap();
        assert_eq!(s.doc.annotations.len(), 2);
        s.dispatch(Command::Undo).unwrap();
        s.dispatch(Command::Undo).unwrap();
        assert!(s.doc.annotations.is_empty());
        assert_eq!(s.dispatch(Command::Undo).unwrap(), Response::History { changed: false, can_undo: false, can_redo: true });
        s.dispatch(Command::Redo).unwrap();
        assert_eq!(s.doc.annotations[0].id, "a1");
    }

    #[test]
    fn update_merges_and_validates() {
        let mut s = Session::default();
        s.dispatch(Command::AddAnnotation { annotation: arrow() }).unwrap();
        s.dispatch(Command::UpdateAnnotation { id: "a1".into(), patch: json!({"style": {"color": "#FF0000"}, "lift": 3.5}) }).unwrap();
        let a = s.doc.annotation("a1").unwrap();
        assert_eq!(a.style.color.to_hex(), "#FF0000");
        assert_eq!(a.style.width, crate::style::Style::default().width, "other style fields survive");
        let Shape::Arrow(Arrow { lift, .. }) = a.shape else { panic!() };
        assert_eq!(lift, 3.5);
        // A bad patch leaves the document and the history untouched.
        let before = s.doc.clone();
        assert!(s.dispatch(Command::UpdateAnnotation { id: "a1".into(), patch: json!({"controls": [[1, 1], [2, 2], [3, 3]]}) }).is_err());
        assert!(s.dispatch(Command::UpdateAnnotation { id: "a1".into(), patch: json!({"style": {"color": "red"}}) }).is_err());
        assert_eq!(s.doc, before);
        s.dispatch(Command::Undo).unwrap();
        assert_eq!(s.doc.annotation("a1").unwrap().style.color.to_hex(), "#FFFFFF");
    }

    #[test]
    fn duplicate_ids_and_missing_ids_are_errors() {
        let mut s = Session::default();
        let mut a = arrow();
        a.id = "x".into();
        s.dispatch(Command::AddAnnotation { annotation: a.clone() }).unwrap();
        assert_eq!(s.dispatch(Command::AddAnnotation { annotation: a }), Err(CommandError::DuplicateId("x".into())));
        assert_eq!(s.dispatch(Command::DeleteAnnotation { id: "nope".into() }), Err(CommandError::NotFound("nope".into())));
    }

    #[test]
    fn detections_and_team_overrides() {
        let mut s = Session::default();
        s.dispatch(serde_json::from_value(json!({"command": "set_teams", "teams": [
            {"id": "home", "name": "Man City", "kit": ["#6CABDD"]}, {"id": "away", "kit": ["#034694"]}]})).unwrap()).unwrap();
        let det = |class: &str| json!({"class": class, "bbox": [0, 0, 10, 20], "foot": [5, 20], "team": null});
        let cmd = json!({"command": "set_detections", "detections": [det("person"), det("person"), det("ball")]});
        s.dispatch(serde_json::from_value(cmd).unwrap()).unwrap();
        let ids: Vec<&str> = s.doc.detections.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["p1", "p2", "ball"]);
        s.dispatch(Command::AssignPlayer { id: "p2".into(), team: Some("away".into()), role: None, locked: true, roster_id: None }).unwrap();
        assert_eq!(s.doc.detection("p2").unwrap().team.as_deref(), Some("away"));
        assert!(s.doc.detection("p2").unwrap().locked);
        assert!(s.dispatch(Command::AssignPlayer { id: "p1".into(), team: Some("nobody".into()), role: None, locked: true, roster_id: None }).is_err());
        s.dispatch(Command::AssignPlayer { id: "p2".into(), team: None, role: Some(Role::Referee), locked: true, roster_id: None }).unwrap();
        assert_eq!(s.doc.detection("p2").unwrap().team, None);
        // Removing a team clears it from detections.
        s.dispatch(Command::AssignPlayer { id: "p1".into(), team: Some("home".into()), role: None, locked: false, roster_id: None }).unwrap();
        s.dispatch(Command::SetTeams { teams: vec![] }).unwrap();
        assert_eq!(s.doc.detection("p1").unwrap().team, None);
        s.dispatch(Command::Undo).unwrap();
        assert_eq!(s.doc.detection("p1").unwrap().team.as_deref(), Some("home"));
    }

    #[test]
    fn commands_are_json() {
        let c: Command = serde_json::from_value(json!({"command": "update_annotation", "id": "a1", "patch": {"hidden": true}})).unwrap();
        assert!(matches!(c, Command::UpdateAnnotation { .. }));
        let r = serde_json::to_value(Response::Id { id: "a1".into() }).unwrap();
        assert_eq!(r, json!({"result": "id", "id": "a1"}));
    }
    #[test]
    fn deleting_several_and_joining_links_are_one_undo_step_each() {
        use crate::annotation::{Link, Shape, Space};
        use crate::style::Style;
        let link = |id: &str, pts: Vec<[f64; 2]>| Annotation {
            id: id.into(),
            layer: Default::default(),
            space: Space::Pitch,
            hidden: false,
            follow: Vec::new(),
            follow_points: Vec::new(),
            style: Style::default(),
            shape: Shape::Link(Link { points: pts, dashed: false }),
        };
        let mut s = Session::default();
        // A 3-player link, and a 2-player one that starts (give or take) where the first ends,
        // drawn the other way round.
        s.dispatch(Command::AddAnnotation { annotation: link("a", vec![[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]]) }).unwrap();
        s.dispatch(Command::AddAnnotation { annotation: link("b", vec![[10.0, 8.0], [10.3, 0.2]]) }).unwrap();
        s.dispatch(Command::AddAnnotation { annotation: link("c", vec![[-5.0, 0.0], [-9.0, 0.0]]) }).unwrap();
        let r = s.dispatch(Command::JoinLinks { ids: vec!["a".into(), "b".into(), "c".into()] }).unwrap();
        assert_eq!(r, Response::Id { id: "a".into() });
        assert_eq!(s.doc.annotations.len(), 1);
        let Shape::Link(l) = &s.doc.annotations[0].shape else { panic!("a link") };
        // c joins at a's start (a 5 m gap: a new segment), b at its end (the shared player once).
        assert_eq!(l.points, vec![[-9.0, 0.0], [-5.0, 0.0], [0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 8.0]]);
        s.dispatch(Command::Undo).unwrap();
        assert_eq!(s.doc.annotations.len(), 3, "one undo brings all three back");
        assert!(s.dispatch(Command::JoinLinks { ids: vec!["a".into()] }).is_err());
        s.dispatch(Command::DeleteAnnotations { ids: vec!["a".into(), "c".into()] }).unwrap();
        assert_eq!(s.doc.annotations.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert!(s.dispatch(Command::DeleteAnnotations { ids: vec!["b".into(), "nope".into()] }).is_err(), "all or nothing");
        assert_eq!(s.doc.annotations.len(), 1);
        s.dispatch(Command::Undo).unwrap();
        assert_eq!(s.doc.annotations.len(), 3);
    }

    #[test]
    fn rectangle_and_ellipse_zones_from_two_corners() {
        use crate::annotation::{Zone, ZoneKind};
        let r = Zone { points: vec![[0.0, 0.0], [20.0, 10.0]], kind: ZoneKind::Rectangle };
        assert_eq!(r.outline(), vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]]);
        let e = Zone { points: vec![[0.0, 0.0], [20.0, 10.0]], kind: ZoneKind::Ellipse };
        let o = e.outline();
        assert!(o.len() > 40 && o.iter().all(|p| (((p[0] - 10.0) / 10.0).powi(2) + ((p[1] - 5.0) / 5.0).powi(2) - 1.0).abs() < 1e-9));
        // Polygons are unchanged, and saved files without a kind are polygons.
        let z: Zone = serde_json::from_str(r#"{"points": [[0,0],[1,0],[0,1]]}"#).unwrap();
        assert_eq!(z.kind, ZoneKind::Polygon);
        assert!(!serde_json::to_string(&z).unwrap().contains("kind"));
    }
}
