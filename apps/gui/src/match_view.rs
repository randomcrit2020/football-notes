//! Match data in the editor: linking a match (TheAnalyst file or a pasted line-up), the label
//! template, and saying who a detected player is.

use football_notes_core::fixture::{self, Match, Side};
use football_notes_core::players::Detection;
use football_notes_data::roster;
use rune::{Color, El, FileDialogOptions, Tx, col, el, row, text};
use rune_kit::{Button, Checkbox, Kit, TextArea, TextInput};
use serde_json::{Value, json};

use crate::state::{Gui, PasteDialog};
use crate::theme::*;

/// The match the open frame uses: its own, else the gallery's.
pub fn current_match(g: &Gui) -> Option<Match> {
    g.doc.fixture.clone().or_else(|| g.gallery.as_ref()?.pointer("/house/match").and_then(|m| serde_json::from_value(m.clone()).ok()))
}

fn house_template(g: &Gui) -> Option<String> {
    g.gallery.as_ref()?.pointer("/house/label_template")?.as_str().map(String::from)
}

/// The label template in force: the frame's, else the gallery's, else the default.
/// Who detection `d` is, as labels say it ("(17) E. Fernández"), when they are matched to the
/// line-up.
pub fn player_name(g: &Gui, d: &Detection) -> Option<String> {
    let (t, p) = g.doc.fixture.as_ref()?.player(d.roster_id.as_deref()?)?;
    Some(fixture::label_text(&template_in_force(g), t, p))
}

pub fn template_in_force(g: &Gui) -> String {
    g.doc.label_template.clone().or_else(|| house_template(g)).unwrap_or_else(|| fixture::DEFAULT_LABEL_TEMPLATE.to_string())
}

/// A team's shirt colour: from the match, else as measured in the frame.
fn team_colour(g: &Gui, t: &football_notes_core::fixture::MatchTeam) -> Color {
    t.kit.first().or_else(|| g.doc.teams.iter().find(|x| x.id == t.side.id())?.kit.first()).copied().map(rgba).unwrap_or(muted())
}

/// Whether match data goes to the whole gallery.
fn scope(g: &Gui) -> &'static str {
    if g.gallery.is_some() && g.match_for_gallery { "gallery" } else { "frame" }
}

pub fn load_match_dialog(tx: &mut Tx) {
    let opts = FileDialogOptions::new().filter("TheAnalyst match files", &["json"]).filter("All files", &["*"]);
    tx.open_file(opts, |g: &mut Gui, r, _: &mut Tx| match r {
        Ok(Some(p)) => {
            let scope = scope(g);
            g.exec("load_match", json!({"path": p, "scope": scope}), None);
        }
        Ok(None) => {}
        Err(e) => g.error = Some(format!("load match: {e}")),
    });
}

/// The frame inspector's Match section.
pub fn match_section(g: &Gui, k: &Kit) -> El {
    let m = current_match(g);
    let mut body = Vec::new();
    match &m {
        Some(m) => {
            body.push(label(m.title()).wrap());
            if let Some(d) = &m.date {
                body.push(small(d.clone()));
            }
            for t in &m.teams {
                let starters = t.players.iter().filter(|p| p.starter).count();
                let line = format!("{} · {} players{}", if t.code.is_empty() { t.side.id().to_string() } else { t.code.clone() }, t.players.len(), if starters > 0 { format!(", {starters} starting") } else { String::new() });
                body.push(row().key(format!("match-team-{}", t.side.id())).gap(8.0).center_y().child(dot(team_colour(g, t), 10.0)).child(label(t.name.clone()).grow(1.0)).child(small(line)));
            }
        }
        None => body.push(small("Link the match to name players from the line-ups: a TheAnalyst file (theanalyst_<match>_*.json), or a line-up pasted from anywhere.").wrap()),
    }
    body.push(
        row()
            .key("match-buttons")
            .gap(6.0)
            .flex_wrap()
            .child(Button::new("Load match file…").on_press(|_: &mut Gui, tx: &mut Tx| load_match_dialog(tx)).help("Any theanalyst_<matchId>_*.json; the other files of the match are found next to it").build(k).key("load-match"))
            .child(Button::new("Paste line-up…").on_press(|g: &mut Gui| g.paste = Some(PasteDialog { text: rune::TextEdit::new("") })).build(k).key("paste-lineup")),
    );
    if g.gallery.is_some() {
        body.push(Checkbox::new(g.match_for_gallery).label("For the whole gallery").on_toggle(|g: &mut Gui| g.match_for_gallery = !g.match_for_gallery).build(k).key("match-gallery"));
    }
    if m.is_some() {
        body.push(field(
            "f-template",
            "Labels say",
            TextInput::new(&g.template)
                .placeholder(fixture::DEFAULT_LABEL_TEMPLATE)
                .on_edit(|g: &mut Gui| &mut g.template)
                .on_submit(|g: &mut Gui, _: &mut Tx| apply_template(g))
                .build(k)
                .key("template"),
        ));
        body.push(small("{shirtNumber} {matchName} {firstName} {lastName} {shortFirstName} {shortLastName} {position} {team} {teamCode}. Enter applies it to every player label.").wrap());
        body.push(Button::new("Unlink match").on_press(|g: &mut Gui| {
            let scope = scope(g);
            g.exec("unlink_match", json!({"scope": scope}), None);
        }).build(k).key("unlink-match"));
    }
    section("s-match", "Match", body)
}

fn apply_template(g: &mut Gui) {
    let t = g.template.text.trim().to_string();
    let template = if t.is_empty() || t == fixture::DEFAULT_LABEL_TEMPLATE { None } else { Some(t) };
    if scope(g) == "gallery" {
        // The gallery's template, and this frame follows it.
        g.exec("set_house_style", json!({"label_template": template.clone().unwrap_or_default()}), None);
        if g.doc.label_template.is_some() {
            g.exec_quiet("set_label_template", json!({"template": null}));
        }
    } else {
        g.exec("set_label_template", json!({"template": template}), None);
    }
}

/// The player inspector's "Who is this" section: the line-up of the player's team, by number.
pub fn roster_section(g: &Gui, d: &Detection, k: &Kit) -> Option<El> {
    let m = g.doc.fixture.as_ref()?;
    let mut body = Vec::new();
    let template = template_in_force(g);
    let named = d.roster_id.as_deref().and_then(|r| m.player(r));
    if let Some((t, p)) = named {
        body.push(row().key("who-now").gap(8.0).center_y().child(label(fixture::label_text(&template, t, p)).grow(1.0)).child(small(t.name.clone())));
        let pid = d.id.clone();
        let forget = d.id.clone();
        let change = d.id.clone();
        let label_btn = match crate::context_menu::player_label(g, d).map(|a| a.id.clone()) {
            Some(lid) => Button::new("Edit label…").on_press(move |g: &mut Gui| crate::context_menu::rename(g, &lid)).build(k).key("label-player"),
            None => Button::new("Add name label").on_press(move |g: &mut Gui| g.exec("label_player", json!({"id": pid}), Some(Box::new(crate::state::select_new)))).build(k).key("label-player"),
        };
        let open = g.roster_open.as_deref() == Some(d.id.as_str());
        body.push(
            row()
                .key("who-actions")
                .gap(6.0)
                .flex_wrap()
                .child(label_btn)
                .child(
                    Button::new(if open { "Close list" } else { "Change…" })
                        .on_press(move |g: &mut Gui| g.roster_open = if g.roster_open.as_deref() == Some(change.as_str()) { None } else { Some(change.clone()) })
                        .build(k)
                        .key("change-player"),
                )
                .child(Button::new("Forget").on_press(move |g: &mut Gui| g.exec_quiet("assign_player", json!({"id": forget, "roster_id": ""}))).build(k).key("forget-player")),
        );
        if !open {
            body.push(next_player_button(g, d, k));
            return Some(section("s-who", "Who is this", body));
        }
    }
    body.push(
        TextInput::new(&g.roster_search)
            .placeholder("Search name or number")
            .on_edit(|g: &mut Gui| &mut g.roster_search)
            .build(k)
            .key("roster-search"),
    );
    // The player's own team first; without a team, both sides.
    let side = d.team.as_deref().and_then(|t| m.teams.iter().find(|x| x.side.id() == t)).map(|t| t.side);
    let query = g.roster_search.text.trim().to_lowercase();
    let taken: std::collections::HashMap<&str, &str> = g.doc.detections.iter().filter_map(|x| Some((x.roster_id.as_deref()?, x.id.as_str()))).collect();
    for t in m.teams.iter().filter(|t| side.is_none_or(|s| s == t.side) || !query.is_empty()) {
        let mut list = col().key(format!("roster-{}", t.side.id())).gap(1.0);
        let mut shown = 0;
        for p in t.by_number() {
            let number = p.shirt_number.map(|n| n.to_string()).unwrap_or_default();
            let hay = format!("{number} {} {} {}", p.match_name, p.first_name, p.last_name).to_lowercase();
            if !query.is_empty() && !query.split_whitespace().all(|w| hay.contains(w)) {
                continue;
            }
            shown += 1;
            let on = d.roster_id.as_deref() == Some(p.id.as_str());
            let note = match (p.starter, p.on, p.off) {
                (_, Some(m), _) => format!("on {m}'"),
                (true, _, Some(m)) => format!("off {m}'"),
                (false, None, _) => "sub".into(),
                _ => String::new(),
            };
            let elsewhere = taken.get(p.id.as_str()).filter(|x| **x != d.id).map(|x| format!("is {x}")).unwrap_or_default();
            let (pid, rid) = (d.id.clone(), p.id.clone());
            let shown_as = fixture::label_text(&template, t, p);
            list = list.child(
                row()
                    .key(format!("roster-{}", p.id))
                    .role("button")
                    .label(p.match_name.clone())
                    .h(24.0)
                    .px(6.0)
                    .gap(8.0)
                    .radius(4.0)
                    .center_y()
                    .fill(if on { Color { a: 0.22, ..accent() } } else { Color::TRANSPARENT })
                    .hover_fill(card_hover())
                    .opacity(if p.starter || p.on.is_some() { 1.0 } else { 0.7 })
                    .on_press(move |g: &mut Gui| pick_name(g, &pid, &rid, &shown_as))
                    .child(text(number).font(rune::TextStyle::new(12.0, 600.0)).color(text_color()).w(24.0))
                    .child(label(p.match_name.clone()).grow(1.0).min_w(0.0).truncate())
                    .child(small(if elsewhere.is_empty() { note } else { elsewhere })),
            );
        }
        if shown > 0 {
            body.push(row().key(format!("roster-head-{}", t.side.id())).gap(8.0).pt(6.0).center_y().child(dot(team_colour(g, t), 9.0)).child(small(t.name.clone())));
            body.push(list);
        }
    }
    body.push(small("Click a name: the player gets that team, and labels can say who they are.").wrap());
    body.push(next_player_button(g, d, k));
    Some(section("s-who", "Who is this", body))
}

/// A name picked from the line-up for player `pid`: the list folds away, the status line says
/// so, and a name label they already had is rewritten to the new name.
fn pick_name(g: &mut Gui, pid: &str, rid: &str, shown_as: &str) {
    g.roster_open = None;
    g.roster_search = rune::TextEdit::new("");
    let old_label = g.doc.detection(pid).and_then(|d| crate::context_menu::player_label(g, d)).map(|a| a.id.clone());
    g.exec_quiet("assign_player", json!({"id": pid, "roster_id": rid}));
    if let Some(lid) = old_label {
        g.exec_quiet("update_annotation", json!({"id": lid, "patch": {"text": shown_as, "roster_id": rid}}));
    }
    g.status = format!("{pid} is now {shown_as}");
}

/// The next person in the picture without a name (left to right, the same team first).
pub fn next_unnamed(g: &Gui, d: &Detection) -> Option<String> {
    let mut people: Vec<&Detection> = g.doc.detections.iter().filter(|x| x.class == football_notes_core::players::Class::Person && x.id != d.id && x.roster_id.is_none() && x.role != football_notes_core::players::Role::Other && x.role != football_notes_core::players::Role::Referee).collect();
    people.sort_by(|a, b| (a.team != d.team).cmp(&(b.team != d.team)).then(a.foot[0].total_cmp(&b.foot[0])));
    // After this player in reading order, wrapping round.
    let same: Vec<&&Detection> = people.iter().filter(|x| x.team == d.team).collect();
    same.iter().find(|x| x.foot[0] > d.foot[0]).or(same.first()).map(|x| x.id.clone()).or_else(|| people.first().map(|x| x.id.clone()))
}

fn next_player_button(g: &Gui, d: &Detection, k: &Kit) -> El {
    let next = next_unnamed(g, d);
    Button::new("Next unnamed player →")
        .disabled(next.is_none())
        .on_press(move |g: &mut Gui| {
            if let Some(n) = &next {
                g.select(None);
                g.selected_player = Some(n.clone());
                g.roster_open = None;
            }
        })
        .help("Selects the next player in the picture who has no name yet")
        .build(k)
        .key("next-player")
}

/// Line-up names offered in the name dialog for `player`: (text for the button, roster id).
pub fn name_choices(g: &Gui, player: &str) -> Vec<(String, String)> {
    let Some(m) = &g.doc.fixture else { return Vec::new() };
    let Some(d) = g.doc.detection(player) else { return Vec::new() };
    let template = template_in_force(g);
    let side = d.team.as_deref().and_then(|t| m.teams.iter().find(|x| x.side.id() == t));
    let teams: Vec<_> = match side {
        Some(t) => vec![t],
        None => m.teams.iter().collect(),
    };
    teams.into_iter().flat_map(|t| t.by_number().into_iter().filter(|p| p.starter || p.on.is_some()).map(move |p| (t, p))).map(|(t, p)| (fixture::label_text(&template, t, p), p.id.clone())).collect()
}

/// The paste-a-line-up dialog: text on the left, the players read from it on the right.
pub fn paste_dialog(g: &Gui, k: &Kit) -> Option<El> {
    let d = g.paste.as_ref()?;
    let groups = roster::parse(&d.text.text);
    let total: usize = groups.iter().map(|g| g.rows.len()).sum();
    let mut read = col().key("paste-read").gap(8.0).grow(1.0).min_w(0.0).h(380.0).scroll(rune::ScrollSpec::default());
    if total == 0 {
        read = read.child(small("Players appear here as you paste: numbered lists, \"Name (10)\", spreadsheet rows, or \"Arsenal (4-3-3): Raya; White, Saliba … Subs: …\".").wrap());
    }
    let sides = [Side::Home, Side::Away];
    for (gi, grp) in groups.iter().enumerate().filter(|(_, g)| !g.rows.is_empty()) {
        let title = grp.team.clone().unwrap_or_else(|| "Players".into());
        let starters = grp.rows.iter().filter(|r| r.starter).count();
        read = read.child(row().key(format!("paste-head-{gi}")).gap(8.0).center_y().child(label(title).grow(1.0)).child(small(format!("{starters} starting, {} on the bench", grp.rows.len() - starters))));
        let mut list = col().key(format!("paste-rows-{gi}")).gap(1.0);
        for (ri, r) in grp.rows.iter().enumerate() {
            let mut name = r.name.clone();
            if r.captain {
                name.push_str(" (c)");
            }
            if r.goalkeeper {
                name.push_str(" (GK)");
            }
            list = list.child(
                row()
                    .key(format!("paste-row-{gi}-{ri}"))
                    .h(20.0)
                    .gap(8.0)
                    .center_y()
                    .opacity(if r.starter { 1.0 } else { 0.7 })
                    .child(text(r.shirt_number.map(|n| n.to_string()).unwrap_or_else(|| "–".into())).font(rune::TextStyle::new(12.0, 600.0)).color(text_color()).w(24.0))
                    .child(label(name).grow(1.0).min_w(0.0).truncate())
                    .child(match &r.note {
                        Some(n) => text(n.clone()).font(rune::TextStyle::new(11.0, 400.0)).color(warn()),
                        None => small(if r.starter { "" } else { "sub" }),
                    }),
            );
        }
        read = read.child(list);
        let mut use_row = row().key(format!("paste-use-{gi}")).gap(6.0);
        for side in sides {
            let rows = grp.rows.clone();
            let team = grp.team.clone();
            use_row = use_row.child(
                Button::new(if side == Side::Home { "Use as home" } else { "Use as away" })
                    .on_press(move |g: &mut Gui| {
                        let scope = scope(g);
                        g.exec("set_roster", json!({"side": side, "name": team, "players": rows, "scope": scope}), None);
                    })
                    .build(k)
                    .key(format!("paste-{gi}-{}", side.id())),
            );
        }
        read = read.child(use_row);
    }
    let named: Vec<_> = groups.iter().filter(|g| !g.rows.is_empty()).collect();
    let both = (named.len() == 2).then(|| {
        let pairs: Vec<(Side, Option<String>, Vec<roster::Row>)> = named.iter().zip(sides).map(|(grp, s)| (s, grp.team.clone(), grp.rows.clone())).collect();
        Button::new("Use both (first is home)")
            .on_press(move |g: &mut Gui| {
                let scope = scope(g);
                for (side, team, rows) in &pairs {
                    g.exec("set_roster", json!({"side": side, "name": team, "players": rows, "scope": scope}), None);
                }
                g.paste = None;
            })
            .build(k)
            .key("paste-both")
    });
    let card = col()
        .key("paste-card")
        .w(820.0)
        .padding(18.0)
        .gap(12.0)
        .radius(10.0)
        .fill(card())
        .border(1.0, border())
        .child(label("Paste a line-up"))
        .child(
            row()
                .key("paste-body")
                .gap(14.0)
                .child(
                    col().key("paste-left").w(380.0).gap(6.0).child(
                        TextArea::new(&d.text)
                            .rows(18)
                            .return_inserts_newline(true)
                            .placeholder("Arsenal (4-3-3): Raya; White, Saliba, Gabriel, Calafiori; Ødegaard (c), Rice, Merino; Saka, Havertz, Martinelli. Subs: Neto, Trossard")
                            .on_edit(|g: &mut Gui| &mut g.paste.as_mut().expect("dialog open").text)
                            .build(k)
                            .key("paste-text"),
                    ).child(small("Fix a name or number in the text; the list follows.").wrap()),
                )
                .child(read),
        )
        .child(row().key("paste-actions").gap(6.0).justify_end().children(both).child(el().grow(1.0)).child(Button::new("Close").on_press(|g: &mut Gui| g.paste = None).build(k).key("paste-close")));
    Some(el().key("paste-dialog").absolute(0.0, 0.0).w_full().h_full().center().fill(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.45 }).child(card.modal(true, |g: &mut Gui| g.paste = None)))
}

/// After a pasted side is set, a short status.
pub fn describe(name: &str, v: &Value) -> Option<String> {
    match name {
        "load_match" | "set_roster" => {
            let title = v.pointer("/match/title").and_then(Value::as_str).unwrap_or("the match");
            Some(match v.get("entries").and_then(Value::as_array) {
                Some(e) => format!("Linked {title} to {} pictures", e.len()),
                None => format!("Linked {title}"),
            })
        }
        "unlink_match" => Some("Match unlinked".into()),
        "label_player" => v.get("text").and_then(Value::as_str).map(|t| format!("Labelled {t}")),
        _ => None,
    }
}
