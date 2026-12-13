//! Match data for a frame: the two teams, their kits and line-ups, from a provider
//! (TheAnalyst/Opta) or pasted by hand. It is stored in the project (and can be set for a whole
//! gallery), so labels and the player picker work without the source files.

use serde::{Deserialize, Serialize};

use crate::players::Team;
use crate::style::Color;

/// What a label says about a player unless the frame or gallery says otherwise.
pub const DEFAULT_LABEL_TEMPLATE: &str = "({shirtNumber}) {matchName}";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Home,
    Away,
}

impl Side {
    /// The team id this side gets in `Document::teams`.
    pub fn id(self) -> &'static str {
        match self {
            Side::Home => "home",
            Side::Away => "away",
        }
    }
}

/// One match: who played, in what, and the line-ups.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Match {
    /// `theanalyst`, or `manual` for pasted line-ups.
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    /// The file it was loaded from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// "Fulham vs Brentford".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Home first.
    #[serde(default)]
    pub teams: Vec<MatchTeam>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MatchTeam {
    pub side: Side,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub name: String,
    /// Three-letter code ("FUL").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// Kit colours worn in this match, shirt first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kit: Vec<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formation: Option<String>,
    /// Starters, then substitutes.
    #[serde(default)]
    pub players: Vec<RosterPlayer>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RosterPlayer {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shirt_number: Option<u32>,
    /// The name broadcasters show ("B. Leno", "Rodrigo Muniz").
    pub match_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub first_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub short_first_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub short_last_name: String,
    /// "Goalkeeper", "Defender", … ("Substitute" for the bench).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub position: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub position_side: String,
    #[serde(default)]
    pub starter: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub captain: bool,
    /// Minute brought on (substitutes who played).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<u32>,
    /// Minute taken off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off: Option<u32>,
}

impl Match {
    pub fn team(&self, side: Side) -> Option<&MatchTeam> {
        self.teams.iter().find(|t| t.side == side)
    }

    pub fn team_mut(&mut self, side: Side) -> Option<&mut MatchTeam> {
        self.teams.iter_mut().find(|t| t.side == side)
    }

    /// A player by id, with their team.
    pub fn player(&self, id: &str) -> Option<(&MatchTeam, &RosterPlayer)> {
        self.teams.iter().find_map(|t| t.players.iter().find(|p| p.id == id).map(|p| (t, p)))
    }

    /// The teams for `Document::teams`: ids `home` and `away`, the match's names and kits.
    pub fn document_teams(&self) -> Vec<Team> {
        let mut teams: Vec<Team> = self
            .teams
            .iter()
            .map(|t| Team { id: t.side.id().into(), name: t.name.clone(), kit: t.kit.clone(), goalkeeper: Vec::new(), measured: t.kit.is_empty() })
            .collect();
        teams.sort_by_key(|t| t.id != "home");
        teams
    }

    /// "Fulham vs Brentford", from the teams when there is no description.
    pub fn title(&self) -> String {
        if !self.description.is_empty() {
            return self.description.clone();
        }
        let name = |s| self.team(s).map(|t| t.name.as_str()).filter(|n| !n.is_empty()).unwrap_or("?");
        format!("{} vs {}", name(Side::Home), name(Side::Away))
    }
}

impl MatchTeam {
    /// Players by shirt number (players without one last), starters and substitutes together.
    pub fn by_number(&self) -> Vec<&RosterPlayer> {
        let mut v: Vec<&RosterPlayer> = self.players.iter().collect();
        v.sort_by_key(|p| (p.shirt_number.is_none(), p.shirt_number, p.match_name.clone()));
        v
    }
}

/// A label's text for `p` from `template`.
///
/// Placeholders: `{shirtNumber}`, `{matchName}`, `{firstName}`, `{lastName}`,
/// `{shortFirstName}`, `{shortLastName}`, `{position}`, `{team}`, `{teamCode}`. Unknown ones
/// are left as written. A placeholder with no value is dropped together with brackets that held
/// only it, so `({shirtNumber}) {matchName}` reads `Kevin` for a player without a number.
pub fn label_text(template: &str, team: &MatchTeam, p: &RosterPlayer) -> String {
    let number = p.shirt_number.map(|n| n.to_string()).unwrap_or_default();
    let value = |name: &str| -> Option<&str> {
        Some(match name {
            "shirtNumber" => &number,
            "matchName" => &p.match_name,
            "firstName" => &p.first_name,
            "lastName" => &p.last_name,
            "shortFirstName" => &p.short_first_name,
            "shortLastName" => &p.short_last_name,
            "position" => &p.position,
            "team" => &team.name,
            "teamCode" => &team.code,
            _ => return None,
        })
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                match value(name) {
                    Some(v) => out.push_str(v),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    for empty in ["()", "[]", "( )", "[ ]"] {
        out = out.replace(empty, "");
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team() -> MatchTeam {
        MatchTeam { side: Side::Home, name: "Fulham".into(), code: "FUL".into(), ..Default::default() }
    }

    #[test]
    fn templates() {
        let p = RosterPlayer { id: "x".into(), shirt_number: Some(9), match_name: "Rodrigo Muniz".into(), first_name: "Rodrigo".into(), last_name: "Muniz Carvalho".into(), ..Default::default() };
        assert_eq!(label_text(DEFAULT_LABEL_TEMPLATE, &team(), &p), "(9) Rodrigo Muniz");
        assert_eq!(label_text("{matchName} #{shirtNumber} · {teamCode}", &team(), &p), "Rodrigo Muniz #9 · FUL");
        assert_eq!(label_text("{matchName} {unknown}", &team(), &p), "Rodrigo Muniz {unknown}");
        let kevin = RosterPlayer { id: "k".into(), match_name: "Kevin".into(), ..Default::default() };
        assert_eq!(label_text(DEFAULT_LABEL_TEMPLATE, &team(), &kevin), "Kevin");
        assert_eq!(label_text("{matchName} {", &team(), &kevin), "Kevin {");
    }

    #[test]
    fn teams_for_the_document() {
        let m = Match {
            teams: vec![
                MatchTeam { side: Side::Away, name: "Brentford".into(), kit: vec![Color::rgb(31, 31, 56)], ..Default::default() },
                MatchTeam { side: Side::Home, name: "Fulham".into(), kit: vec![Color::rgb(255, 255, 255)], ..Default::default() },
            ],
            ..Default::default()
        };
        let t = m.document_teams();
        assert_eq!((t[0].id.as_str(), t[0].name.as_str()), ("home", "Fulham"));
        assert_eq!(t[1].id, "away");
        assert!(!t[0].measured);
        assert_eq!(m.title(), "Fulham vs Brentford");
    }
}
