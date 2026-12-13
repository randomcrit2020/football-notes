//! Match data in the app: loading TheAnalyst files or pasted line-ups, linking them to the frame
//! or the whole gallery, naming players, and fonts for labels.

use football_notes_core::annotation::{Shape, Space};
use football_notes_core::command::Command;
use football_notes_core::fixture::{self, Match, MatchTeam, Side};
use football_notes_core::players::{Class, Team};
use football_notes_core::style::Color;
use football_notes_data::roster::{self, Row};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{ApiError, App, ErrorKind, Output, failed, invalid};

/// Where match data goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The open frame only.
    #[default]
    Frame,
    /// The gallery: every entry without a match of its own (and entries with the same match),
    /// and every entry added later.
    Gallery,
}

fn plain(value: Value) -> Result<Output, ApiError> {
    Ok(Output { value, image: None })
}

/// A short description of a match for results.
pub fn match_summary(m: &Match) -> Value {
    json!({
        "title": m.title(),
        "date": m.date,
        "source": m.source,
        "teams": m.teams.iter().map(|t| json!({
            "side": t.side.id(), "name": t.name, "code": t.code, "kit": t.kit, "formation": t.formation,
            "players": t.players.len(), "starters": t.players.iter().filter(|p| p.starter).count(),
        })).collect::<Vec<_>>(),
    })
}

/// The teams after linking `m`: the match's, keeping how the frame already split its players
/// when the match has no kit colours.
fn teams_for(m: &Match, current: &[Team]) -> (Vec<Team>, Vec<(String, String)>) {
    let mut teams = m.document_teams();
    let mut renames = Vec::new();
    let with_kits = teams.iter().filter(|t| !t.kit.is_empty()).count();
    if with_kits < 2 {
        // No kits from the match: the frame's teams, in order, become home and away.
        for (new, old) in teams.iter_mut().zip(current) {
            if new.kit.is_empty() && !old.kit.is_empty() {
                new.kit = old.kit.clone();
                new.goalkeeper = old.goalkeeper.clone();
                new.measured = old.measured;
            }
            if new.id != old.id {
                renames.push((old.id.clone(), new.id.clone()));
            }
        }
    }
    (teams, renames)
}

impl App {
    /// The gallery's match and label template, when a gallery is open.
    fn house_match(&self) -> (Option<&Match>, Option<&str>) {
        match &self.gallery {
            Some(g) => (g.session.gallery.house.fixture.as_ref(), g.session.gallery.house.label_template.as_deref()),
            None => (None, None),
        }
    }

    /// The label template in force for the open frame.
    pub(crate) fn effective_template(&self) -> String {
        let house = if self.current_entry().is_some() { self.house_match().1.map(String::from) } else { None };
        self.session.doc.label_template.clone().or(house).unwrap_or_else(|| fixture::DEFAULT_LABEL_TEMPLATE.to_string())
    }

    /// Links `m` to the open frame (or unlinks with `None`), as one undo step: sets the teams
    /// from it and splits the found players into them again.
    pub(crate) fn link_match_here(&mut self, m: Option<Match>) -> Result<Value, ApiError> {
        let mut cmds = Vec::new();
        let mut reassigned = false;
        if let Some(m) = &m {
            let doc = &self.session.doc;
            let (teams, renames) = teams_for(m, &doc.teams);
            let mut dets = doc.detections.clone();
            for d in &mut dets {
                if let Some((_, to)) = renames.iter().find(|(from, _)| d.team.as_deref() == Some(from)) {
                    d.team = Some(to.clone());
                }
            }
            let ids: Vec<&str> = teams.iter().map(|t| t.id.as_str()).collect();
            let has_people = dets.iter().any(|d| d.class == Class::Person);
            let kits = teams.iter().filter(|t| !t.kit.is_empty() && !t.measured).count();
            let mut teams = teams.clone();
            if has_people && kits >= 2 {
                // The match gives kit colours: sort the players by them. Players fixed by hand
                // keep their fix, unless their team is gone (then the kits decide).
                if let Ok(frame) = self.frame_rgb() {
                    let relock: Vec<usize> = dets.iter().enumerate().filter(|(_, d)| d.locked && d.team.as_deref().is_some_and(|t| !ids.contains(&t))).map(|(i, _)| i).collect();
                    for &i in &relock {
                        dets[i].locked = false;
                    }
                    teams = football_notes_vision::teams::assign(&frame, &mut dets, &teams, &Default::default());
                    for &i in &relock {
                        dets[i].locked = true;
                    }
                    reassigned = true;
                }
            }
            for d in &mut dets {
                if d.team.as_deref().is_some_and(|t| !ids.contains(&t)) {
                    d.team = None;
                }
            }
            cmds.push(Command::SetDetections { detections: dets, teams: Some(teams) });
        }
        cmds.push(Command::SetMatch { fixture: m.clone() });
        // Labels naming line-up players follow the new names.
        cmds.push(Command::SetLabelTemplate { template: self.session.doc.label_template.clone(), default: Some(self.effective_template()) });
        self.session.dispatch_all(cmds)?;
        let mut out = json!({"teams": self.session.doc.teams.iter().map(|t| json!({"id": t.id, "name": t.name, "kit": t.kit})).collect::<Vec<_>>()});
        if let Some(m) = &m {
            out["match"] = match_summary(m);
            out["reassigned"] = json!(reassigned);
        }
        Ok(out)
    }

    /// Links `m` to the gallery: the house match and teams, and every entry without a match of
    /// its own or with the same one.
    fn link_match_gallery(&mut self, m: Option<Match>) -> Result<Value, ApiError> {
        let old_id = self.gal()?.session.gallery.house.fixture.as_ref().and_then(|f| f.match_id.clone());
        let new = m.clone();
        self.gal_mut()?.session.edit(|g| {
            if let Some(m) = &new {
                g.house.teams = m.document_teams();
            }
            g.house.fixture = new;
            Ok(())
        })?;
        let ids: Vec<String> = self.gal()?.session.gallery.entries.iter().map(|e| e.id.clone()).collect();
        let results = self.for_entries(&ids, |app, _| {
            let own = app.session.doc.fixture.as_ref();
            let follows = own.is_none() || own.is_some_and(|f| f.match_id.is_some() && (f.match_id == old_id || f.match_id == m.as_ref().and_then(|x| x.match_id.clone())));
            if !follows || (m.is_none() && own.is_none()) {
                return Ok(false);
            }
            app.link_match_here(m.clone()).map(|_| true)
        })?;
        let mut linked = Vec::new();
        let mut errors = serde_json::Map::new();
        for (id, r) in results {
            match r {
                Ok(true) => linked.push(id),
                Ok(false) => {}
                Err(e) => {
                    errors.insert(id, json!(e.message));
                }
            }
        }
        let mut out = json!({"entries": linked});
        if let Some(m) = &m {
            out["match"] = match_summary(m);
        }
        if !errors.is_empty() {
            out["errors"] = Value::Object(errors);
        }
        Ok(out)
    }

    fn link(&mut self, m: Option<Match>, scope: Scope) -> Result<Output, ApiError> {
        let value = match scope {
            Scope::Frame => {
                if self.session.doc.media.is_none() {
                    return Err(invalid("open a frame first, or use scope \"gallery\""));
                }
                self.link_match_here(m)?
            }
            Scope::Gallery => self.link_match_gallery(m)?,
        };
        let image = if self.config.preview_width > 0 && self.session.doc.media.is_some() { self.preview(None, true).ok() } else { None };
        Ok(Output { value, image })
    }

    pub(crate) fn load_match(&mut self, path: &str, scope: Scope) -> Result<Output, ApiError> {
        let path = crate::app::absolute(std::path::Path::new(path));
        let m = football_notes_data::theanalyst::load(&path).map_err(|e| match e {
            football_notes_data::Error::Io(..) => ApiError::new(ErrorKind::NotFound, e.to_string()),
            _ => invalid(e),
        })?;
        self.link(Some(m), scope)
    }

    pub(crate) fn unlink_match(&mut self, scope: Scope) -> Result<Output, ApiError> {
        self.link(None, scope)
    }

    pub(crate) fn match_info(&self) -> Result<Output, ApiError> {
        let doc = &self.session.doc;
        let (house, house_template) = self.house_match();
        let (m, from) = match (&doc.fixture, house) {
            (Some(m), _) => (Some(m), "frame"),
            (None, Some(m)) if self.current_entry().is_some() || doc.media.is_none() => (Some(m), "gallery"),
            _ => (None, ""),
        };
        let Some(m) = m else {
            return plain(json!({"match": null, "label_template": self.effective_template()}));
        };
        let who: std::collections::BTreeMap<&str, &str> = doc.detections.iter().filter_map(|d| Some((d.roster_id.as_deref()?, d.id.as_str()))).collect();
        let template = self.effective_template();
        let teams: Vec<Value> = m
            .teams
            .iter()
            .map(|t| {
                let players: Vec<Value> = t
                    .by_number()
                    .into_iter()
                    .map(|p| {
                        let mut v = serde_json::to_value(p).unwrap_or_default();
                        v["label"] = json!(fixture::label_text(&template, t, p));
                        if let Some(d) = who.get(p.id.as_str()) {
                            v["detection"] = json!(d);
                        }
                        v
                    })
                    .collect();
                json!({"side": t.side.id(), "name": t.name, "code": t.code, "kit": t.kit, "formation": t.formation, "players": players})
            })
            .collect();
        plain(json!({
            "match": {"title": m.title(), "date": m.date, "source": m.source, "match_id": m.match_id, "file": m.file, "teams": teams},
            "from": from,
            "label_template": template,
            "frame_template": doc.label_template,
            "gallery_template": house_template,
        }))
    }

    pub(crate) fn set_roster(&mut self, side: Side, name: Option<String>, code: Option<String>, kit: Option<Vec<Color>>, rows: Vec<Row>, scope: Scope) -> Result<Output, ApiError> {
        let base = match scope {
            Scope::Frame => self.session.doc.fixture.clone(),
            Scope::Gallery => self.gal()?.session.gallery.house.fixture.clone(),
        };
        let mut m = base.unwrap_or_else(|| Match { source: "manual".into(), ..Match::default() });
        if m.team(side).is_none() {
            m.teams.push(MatchTeam { side, name: if side == Side::Home { "Home".into() } else { "Away".into() }, ..MatchTeam::default() });
            m.teams.sort_by_key(|t| t.side != Side::Home);
        }
        let t = m.team_mut(side).expect("just added");
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            t.name = n.trim().to_string();
        }
        if let Some(c) = code {
            t.code = c.trim().to_uppercase();
        }
        if let Some(k) = kit {
            t.kit = k;
        }
        t.players = roster::players(side, &rows);
        if m.source == "manual" {
            m.description = m.teams.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(" vs ");
        }
        self.link(Some(m), scope)
    }

    /// Adds a label naming a detection: its line-up player through the label template, or `text`.
    pub(crate) fn label_player(&mut self, id: &str, template: Option<String>, text: Option<String>, style: Option<Value>) -> Result<Output, ApiError> {
        let doc = &self.session.doc;
        let d = doc.detection(id).ok_or_else(|| ApiError::new(ErrorKind::NotFound, format!("no detection {id:?}")))?;
        let player = d.roster_id.as_deref().and_then(|r| doc.fixture.as_ref()?.player(r));
        let template = template.unwrap_or_else(|| self.effective_template());
        let label = match (&text, player) {
            (Some(t), _) if !t.trim().is_empty() => t.trim().to_string(),
            (_, Some((team, p))) => fixture::label_text(&template, team, p),
            _ => return Err(invalid(format!("{id} is not linked to a line-up player: assign_player with roster_id first, or give text"))),
        };
        let (space, at) = match (doc.calibration.is_some(), d.pitch) {
            (true, Some(p)) => (Space::Pitch, p),
            _ => (Space::Screen, d.foot),
        };
        // A ring around the player: point at its centre and start the line at its edge.
        let ring = doc
            .annotations
            .iter()
            .filter(|a| a.space == space && !a.hidden)
            .filter_map(|a| match &a.shape {
                Shape::Ellipse(e) => Some((e.center, e.radius)),
                _ => None,
            })
            .map(|(c, r)| (c, r, ((c[0] - at[0]).powi(2) + (c[1] - at[1]).powi(2)).sqrt()))
            .filter(|(_, r, d)| *d <= r.max(if space == Space::Pitch { 0.6 } else { 15.0 }))
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let target = ring.map_or(at, |r| r.0);
        let space_name = if space == Space::Pitch { "pitch" } else { "screen" };
        let mut ann = json!({"type": "label", "text": label, "target": [round2(target[0]), round2(target[1])], "space": space_name, "layer": "top"});
        if let Some((_, r, _)) = ring {
            ann["gap"] = json!(r);
        }
        if text.is_none()
            && let Some(r) = &d.roster_id
        {
            ann["roster_id"] = json!(r);
        }
        if let Some(s) = style {
            ann["style"] = s;
        }
        let out = self.call_inner_for("add_annotation", json!({ "annotation": ann }))?;
        let id = out.value.get("id").and_then(Value::as_str).ok_or_else(|| failed("add_annotation returned no id"))?.to_string();
        Ok(Output { value: json!({"id": id, "text": label}), image: out.image })
    }

    pub(crate) fn install_font(&mut self, family: &str) -> Result<Output, ApiError> {
        let cache = crate::fonts::cache_dir();
        let got = crate::fonts::install(family, &cache)?;
        if !self.fonts().has_family(&got.family) {
            self.fonts().load_dir(&got.dir);
        }
        self.font_problems.remove(family);
        plain(json!({"family": got.family, "files": got.files, "folder": got.dir.display().to_string(), "already_installed": got.already, "use": {"font": {"family": got.family}}}))
    }

    pub(crate) fn list_fonts(&mut self) -> Result<Output, ApiError> {
        let cache = crate::fonts::cache_dir();
        let installed = crate::fonts::downloaded();
        plain(json!({"downloaded": installed, "folder": cache.display().to_string(), "missing": self.font_problems}))
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `parse_roster`: rows to check before `set_roster`.
pub fn parse_roster(text: &str) -> Value {
    json!({"groups": roster::parse(text)})
}
