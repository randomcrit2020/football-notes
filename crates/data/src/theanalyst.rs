//! TheAnalyst (Opta) match files.
//!
//! One match comes as several files named `theanalyst_<matchId>_<kind>.json` in one folder:
//! `match` (teams, line-ups, substitutions), `matchstats` (kit colours), `matchevent`,
//! `matchexpectedgoals`, `passmatrix`, `matchstream`, `matchstats_detailed`. Any of them finds
//! the others.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use football_notes_core::Color;
use football_notes_core::fixture::{Match, MatchTeam, RosterPlayer, Side};
use serde_json::Value;

use crate::Error;

/// The files of one match.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchFiles {
    pub id: String,
    /// By kind: `match`, `matchstats`, `matchevent`, …
    pub files: BTreeMap<String, PathBuf>,
}

/// `theanalyst_<id>_<kind>.json` → (id, kind).
pub fn parse_name(path: &Path) -> Option<(String, String)> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("theanalyst_")?.strip_suffix(".json")?;
    let (id, kind) = rest.split_once('_')?;
    (!id.is_empty() && !kind.is_empty()).then(|| (id.to_string(), kind.to_string()))
}

/// The match files next to `path` (any one of them) with the same match id.
pub fn match_files(path: &Path) -> Result<MatchFiles, Error> {
    let (id, _) = parse_name(path).ok_or_else(|| Error::Invalid(format!("{} is not a TheAnalyst match file (theanalyst_<matchId>_<kind>.json)", path.display())))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut files = BTreeMap::new();
    let entries = std::fs::read_dir(dir).map_err(|e| Error::Io(dir.display().to_string(), e))?;
    for e in entries.flatten() {
        let p = e.path();
        if let Some((i, kind)) = parse_name(&p)
            && i == id
        {
            files.insert(kind, p);
        }
    }
    Ok(MatchFiles { id, files })
}

fn read(path: &Path) -> Result<Value, Error> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::Io(path.display().to_string(), e))?;
    serde_json::from_str(&text).map_err(|e| Error::Json(path.display().to_string(), e))
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// A number given as a number or a string.
fn n(v: &Value, key: &str) -> Option<u32> {
    match v.get(key)? {
        Value::Number(x) => x.as_u64().map(|x| x as u32),
        Value::String(x) => x.trim().parse().ok(),
        _ => None,
    }
}

/// Loads the match that `path` belongs to: teams, line-ups, substitutions and kits.
pub fn load(path: &Path) -> Result<Match, Error> {
    let files = match_files(path)?;
    let main = files.files.get("match").ok_or_else(|| Error::Invalid(format!("no theanalyst_{}_match.json next to {}", files.id, path.display())))?;
    let m = read(main)?;
    let stats = files.files.get("matchstats").map(|p| read(p)).transpose()?;
    from_json(&m, stats.as_ref(), Some(main))
}

/// The match from the contents of `_match.json` (and `_matchstats.json` for kits).
pub fn from_json(m: &Value, stats: Option<&Value>, file: Option<&Path>) -> Result<Match, Error> {
    let info = m.get("matchInfo").ok_or_else(|| Error::Invalid("no matchInfo: not a TheAnalyst _match.json".into()))?;
    let live = m.get("liveData").cloned().unwrap_or(Value::Null);
    let empty = Vec::new();
    let contestants = info.get("contestant").and_then(Value::as_array).unwrap_or(&empty);
    if contestants.len() != 2 {
        return Err(Error::Invalid(format!("expected two teams, found {}", contestants.len())));
    }
    // Minutes on and off, by player id.
    let mut on = BTreeMap::new();
    let mut off = BTreeMap::new();
    for sub in live.get("substitute").and_then(Value::as_array).unwrap_or(&empty) {
        let minute = n(sub, "timeMin");
        if let Some(m) = minute {
            on.insert(s(sub, "playerOnId"), m);
            off.insert(s(sub, "playerOffId"), m);
        }
    }
    let kits: BTreeMap<String, Vec<Color>> = stats
        .and_then(|st| st.pointer("/liveData/lineUp"))
        .and_then(Value::as_array)
        .unwrap_or(&empty)
        .iter()
        .map(|l| {
            let kit = l.get("kit").cloned().unwrap_or(Value::Null);
            let colours = ["colour1", "colour2", "colour3"].iter().filter_map(|k| kit.get(*k).and_then(Value::as_str).and_then(Color::parse)).collect();
            (s(l, "contestantId"), colours)
        })
        .collect();
    let lineups = live.get("lineUp").and_then(Value::as_array).unwrap_or(&empty);

    let mut teams = Vec::new();
    for c in contestants {
        let id = s(c, "id");
        let side = if s(c, "position") == "away" { Side::Away } else { Side::Home };
        let lineup = lineups.iter().find(|l| s(l, "contestantId") == id);
        let players = lineup
            .and_then(|l| l.get("player"))
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .iter()
            .map(|p| {
                let pid = s(p, "playerId");
                let position = s(p, "position");
                let match_name = Some(s(p, "matchName")).filter(|x| !x.is_empty()).unwrap_or_else(|| format!("{} {}", s(p, "shortFirstName"), s(p, "shortLastName")).trim().to_string());
                RosterPlayer {
                    shirt_number: n(p, "shirtNumber"),
                    match_name,
                    first_name: s(p, "firstName"),
                    last_name: s(p, "lastName"),
                    short_first_name: s(p, "shortFirstName"),
                    short_last_name: s(p, "shortLastName"),
                    starter: !position.is_empty() && position != "Substitute",
                    position,
                    position_side: s(p, "positionSide"),
                    captain: s(p, "captain") == "yes",
                    on: on.get(&pid).copied(),
                    off: off.get(&pid).copied(),
                    id: pid,
                }
            })
            .collect();
        teams.push(MatchTeam {
            side,
            name: Some(s(c, "shortName")).filter(|x| !x.is_empty()).unwrap_or_else(|| s(c, "name")),
            code: s(c, "code"),
            kit: kits.get(&id).cloned().unwrap_or_default(),
            formation: lineup.map(|l| s(l, "formationUsed")).filter(|f| !f.is_empty()),
            players,
            provider_id: Some(id),
        });
    }
    teams.sort_by_key(|t| t.side != Side::Home);
    Ok(Match {
        source: "theanalyst".into(),
        match_id: Some(s(info, "id")).filter(|x| !x.is_empty()),
        file: file.map(|f| f.display().to_string()),
        description: s(info, "description"),
        date: Some(s(info, "date").trim_end_matches('Z').to_string()).filter(|x| !x.is_empty()),
        teams,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> (Value, Value) {
        let m = json!({
            "matchInfo": {
                "id": "59uetp1np8jwtpme47ah0vm6s", "date": "2026-12-12Z", "description": "Fulham vs Brentford",
                "contestant": [
                    {"id": "ful", "name": "Fulham", "shortName": "Fulham", "code": "FUL", "position": "home"},
                    {"id": "bre", "name": "Brentford", "shortName": "Brentford", "code": "BRE", "position": "away"}
                ]
            },
            "liveData": {
                "substitute": [{"contestantId": "ful", "timeMin": 52, "playerOnId": "gg", "playerOffId": "cp"}],
                "lineUp": [
                    {"contestantId": "ful", "formationUsed": "4231", "player": [
                        {"playerId": "bl", "matchName": "B. Leno", "shirtNumber": 1, "position": "Goalkeeper", "positionSide": "Centre", "firstName": "Bernd", "lastName": "Leno"},
                        {"playerId": "ar", "matchName": "A. Robinson", "shirtNumber": "33", "position": "Defender", "captain": "yes"},
                        {"playerId": "cp", "matchName": "César Palacios", "shirtNumber": 8, "position": "Attacking Midfielder"},
                        {"playerId": "gg", "matchName": "Gonzalo García", "shirtNumber": 7, "position": "Substitute"}
                    ]},
                    {"contestantId": "bre", "formationUsed": "4321", "player": [
                        {"playerId": "kf", "shortFirstName": "Caoimhín", "shortLastName": "Kelleher", "shirtNumber": 1, "position": "Goalkeeper"}
                    ]}
                ]
            }
        });
        let stats = json!({"liveData": {"lineUp": [
            {"contestantId": "ful", "kit": {"colour1": "#ffffff", "colour2": "#000000", "type": "home"}},
            {"contestantId": "bre", "kit": {"colour1": "#1f1f38", "type": "away"}}
        ]}});
        (m, stats)
    }

    #[test]
    fn names() {
        assert_eq!(parse_name(Path::new("x/theanalyst_59uetp1np8jwtpme47ah0vm6s_matchstats_detailed.json")), Some(("59uetp1np8jwtpme47ah0vm6s".into(), "matchstats_detailed".into())));
        assert_eq!(parse_name(Path::new("theanalyst_EPL_2026_2026-09-13.json")).map(|x| x.0), Some("EPL".into()));
        assert_eq!(parse_name(Path::new("match.json")), None);
    }

    #[test]
    fn a_match() {
        let (m, stats) = sample();
        let x = from_json(&m, Some(&stats), None).unwrap();
        assert_eq!(x.title(), "Fulham vs Brentford");
        assert_eq!(x.date.as_deref(), Some("2026-12-12"));
        let ful = x.team(Side::Home).unwrap();
        assert_eq!((ful.code.as_str(), ful.formation.as_deref()), ("FUL", Some("4231")));
        assert_eq!(ful.kit.iter().map(|c| c.to_hex()).collect::<Vec<_>>(), ["#FFFFFF", "#000000"]);
        assert_eq!(ful.players.len(), 4);
        let robinson = &ful.players[1];
        assert_eq!((robinson.shirt_number, robinson.captain, robinson.starter), (Some(33), true, true));
        let garcia = &ful.players[3];
        assert_eq!((garcia.starter, garcia.on), (false, Some(52)));
        assert_eq!(ful.players[2].off, Some(52));
        let bre = x.team(Side::Away).unwrap();
        assert_eq!(bre.players[0].match_name, "Caoimhín Kelleher", "built from the short names when matchName is missing");
        assert_eq!(x.player("bl").unwrap().1.first_name, "Bernd");
        // Without the stats file there are no kits, and the teams are measured from the frame.
        let x = from_json(&m, None, None).unwrap();
        assert!(x.team(Side::Home).unwrap().kit.is_empty());
        assert!(x.document_teams()[0].measured);
    }

    #[test]
    fn files_on_disk() {
        let dir = std::env::temp_dir().join(format!("fnotes-theanalyst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (m, stats) = sample();
        let id = "59uetp1np8jwtpme47ah0vm6s";
        std::fs::write(dir.join(format!("theanalyst_{id}_match.json")), m.to_string()).unwrap();
        std::fs::write(dir.join(format!("theanalyst_{id}_matchstats.json")), stats.to_string()).unwrap();
        std::fs::write(dir.join(format!("theanalyst_{id}_matchevent.json")), "{}").unwrap();
        std::fs::write(dir.join("theanalyst_other_match.json"), "{}").unwrap();
        // Any file of the match finds the rest.
        let files = match_files(&dir.join(format!("theanalyst_{id}_matchevent.json"))).unwrap();
        assert_eq!(files.files.keys().collect::<Vec<_>>(), ["match", "matchevent", "matchstats"]);
        let x = load(&dir.join(format!("theanalyst_{id}_matchevent.json"))).unwrap();
        assert_eq!(x.team(Side::Away).unwrap().kit[0].to_hex(), "#1F1F38");
        assert!(x.file.unwrap().ends_with("_match.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
