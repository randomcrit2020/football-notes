//! Line-ups pasted as text: numbered lists, "Name (10)", CSV or tab-separated tables, and
//! broadcaster style ("Arsenal (4-3-3): Raya; White, Saliba (Kiwior 71), … Subs: …").
//!
//! Parsing never fails: it returns rows with notes on anything doubtful, for a cleanup table.

use football_notes_core::fixture::{RosterPlayer, Side};
use serde::{Deserialize, Serialize};

/// One player read from the text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Row {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shirt_number: Option<u32>,
    pub name: String,
    #[serde(default = "yes")]
    pub starter: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub captain: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goalkeeper: bool,
    /// Something to check ("no number", "number 7 twice", "came on 71'").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn yes() -> bool {
    true
}

/// The players of one team, under its heading if the text had one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Group {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formation: Option<String>,
    pub rows: Vec<Row>,
}

const SUB_WORDS: [&str; 5] = ["subs", "substitutes", "bench", "replacements", "reserves"];
const START_WORDS: [&str; 6] = ["starting xi", "starting eleven", "starting", "starters", "line-up", "lineup"];

/// Reads players from `text`; one group per team heading (one group when there is none).
pub fn parse(text: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![Group::default()];
    let mut starter = true;
    let mut explicit_subs = vec![false];
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // "Subs: a, b" / "Arsenal (4-3-3): a; b" / "Arsenal:" — a heading, maybe with players after.
        let mut content = line;
        if let Some((head, rest)) = split_heading(line) {
            let h = head.to_lowercase();
            if SUB_WORDS.iter().any(|w| h == *w || h.starts_with(&format!("{w} "))) {
                starter = false;
                *explicit_subs.last_mut().unwrap() = true;
            } else if START_WORDS.iter().any(|w| h == *w) {
                starter = true;
            } else {
                let (team, formation) = team_heading(head);
                let current = groups.last().unwrap();
                if current.rows.is_empty() && current.team.is_none() {
                    groups.pop();
                    explicit_subs.pop();
                }
                groups.push(Group { team: Some(team), formation, rows: Vec::new() });
                explicit_subs.push(false);
                starter = true;
            }
            content = rest;
        }
        // "… Martinelli. Subs: Neto, …" inside a line.
        let (main, subs) = split_inline_subs(content);
        for (part, is_starter) in [(main, starter), (subs.unwrap_or(""), false)] {
            if part.trim().is_empty() {
                continue;
            }
            if subs.is_some() && !is_starter {
                *explicit_subs.last_mut().unwrap() = true;
            }
            let rows = items(part, is_starter);
            groups.last_mut().unwrap().rows.extend(rows);
        }
        if subs.is_some() {
            starter = false;
        }
    }
    groups.retain(|g| !g.rows.is_empty() || g.team.is_some());
    if groups.is_empty() {
        groups.push(Group::default());
    }
    for (g, explicit) in groups.iter_mut().zip(explicit_subs.iter().chain(std::iter::repeat(&false))) {
        // No "Subs" heading but more than eleven names: the first eleven started.
        if !explicit && g.rows.iter().all(|r| r.starter) && g.rows.len() > 11 {
            for r in g.rows.iter_mut().skip(11) {
                r.starter = false;
            }
        }
        notes(&mut g.rows);
    }
    groups
}

/// `head: rest` when `head` reads like a heading (no digits outside a formation, short).
fn split_heading(line: &str) -> Option<(&str, &str)> {
    let (head, rest) = line.split_once(':')?;
    let head = head.trim();
    if head.is_empty() || head.chars().count() > 40 {
        return None;
    }
    let outside: String = strip_parens(head);
    if outside.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((head, rest.trim()))
}

fn strip_parens(s: &str) -> String {
    let mut depth = 0;
    s.chars()
        .filter(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => return depth == 0,
            }
            false
        })
        .collect()
}

/// "Arsenal (4-3-3)" → ("Arsenal", Some("4-3-3")).
fn team_heading(head: &str) -> (String, Option<String>) {
    let formation = head.find('(').and_then(|i| head[i + 1..].split(')').next()).map(str::trim).filter(|f| f.chars().all(|c| c.is_ascii_digit() || c == '-') && f.contains('-')).map(String::from);
    (strip_parens(head).split_whitespace().collect::<Vec<_>>().join(" "), formation)
}

fn split_inline_subs(s: &str) -> (&str, Option<&str>) {
    let lower = s.to_lowercase();
    for w in SUB_WORDS {
        for pat in [format!("{w}:"), format!("{w} :")] {
            if let Some(i) = lower.find(&pat) {
                // Only as a heading inside the line: at the start or after a sentence break.
                let before = lower[..i].trim_end();
                if before.is_empty() || before.ends_with(['.', ';', ',']) {
                    return (&s[..i], Some(&s[i + pat.len()..]));
                }
            }
        }
    }
    (s, None)
}

/// Players in one piece of text: a list ("a, b, c" or "a; b"), a table row ("10\tName"), or one item.
fn items(s: &str, starter: bool) -> Vec<Row> {
    let fields: Vec<&str> = if s.contains('\t') { s.split('\t').collect() } else { split_top(s) };
    let fields: Vec<&str> = fields.into_iter().map(str::trim).filter(|f| !f.is_empty()).collect();
    if fields.is_empty() {
        return Vec::new();
    }
    // A table row: a number field plus a name (and maybe a position), up to four fields.
    let numbers: Vec<usize> = (0..fields.len()).filter(|&i| number_only(fields[i]).is_some()).collect();
    if (2..=4).contains(&fields.len()) && numbers.len() == 1 && fields.iter().filter(|f| has_letters(f)).count() >= 1 {
        let n = number_only(fields[numbers[0]]);
        let name_field = fields.iter().enumerate().filter(|(i, f)| *i != numbers[0] && has_letters(f) && !is_position(f)).map(|(_, f)| *f).max_by_key(|f| f.len());
        if let Some(name) = name_field {
            if is_header(name) {
                return Vec::new();
            }
            let mut rows = item(name, starter);
            if let Some(r) = rows.first_mut() {
                r.shirt_number = r.shirt_number.or(n);
                r.goalkeeper |= fields.iter().any(|f| is_goalkeeper(f));
            }
            return rows;
        }
    }
    if fields.len() >= 2 && fields.iter().all(|f| is_header(f) || !has_letters(f)) {
        return Vec::new();
    }
    if fields.iter().any(|f| is_header(f)) && fields.len() <= 4 {
        return Vec::new(); // a header row: "No, Name, Position"
    }
    fields.into_iter().flat_map(|f| item(f, starter)).collect()
}

/// Splits on `,` and `;` outside parentheses.
fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' | ';' if depth <= 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn has_letters(s: &str) -> bool {
    s.chars().any(char::is_alphabetic)
}

fn number_only(s: &str) -> Option<u32> {
    let t = s.trim().trim_start_matches('#').trim_end_matches(['.', ')']);
    (!t.is_empty() && t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit())).then(|| t.parse().ok()).flatten()
}

fn is_header(s: &str) -> bool {
    matches!(s.trim().to_lowercase().as_str(), "no" | "no." | "number" | "#" | "name" | "player" | "players" | "pos" | "position" | "shirt" | "squad no")
}

fn is_position(s: &str) -> bool {
    let t = s.trim().to_lowercase();
    matches!(t.as_str(), "gk" | "df" | "mf" | "fw" | "dm" | "am" | "cb" | "lb" | "rb" | "cm" | "lw" | "rw" | "st" | "cf" | "goalkeeper" | "defender" | "midfielder" | "forward" | "striker" | "substitute")
}

fn is_goalkeeper(s: &str) -> bool {
    matches!(s.trim().to_lowercase().trim_matches(['(', ')']), "gk" | "g" | "goalkeeper")
}

/// One player: "10 Mbappé", "Mbappé (10)", "1. Raya", "#7 Saka", "Ødegaard (c)",
/// "Saliba (Kiwior 71)" (Kiwior came on: a second, bench row).
fn item(s: &str, starter: bool) -> Vec<Row> {
    let mut s = s.trim().trim_start_matches(['-', '*', '•', '–', '·']).trim().to_string();
    let mut row = Row { starter, ..Row::default() };
    let mut extra = Vec::new();
    // Parenthesised notes.
    while let Some(open) = s.find(['(', '[']) {
        let close_char = if s[open..].starts_with('(') { ')' } else { ']' };
        let Some(len) = s[open..].find(close_char) else { break };
        let inner = s[open + 1..open + len].trim().to_string();
        s.replace_range(open..open + len + 1, " ");
        let lower = inner.to_lowercase();
        if let Some(n) = number_only(&inner) {
            row.shirt_number = row.shirt_number.or(Some(n));
        } else if matches!(lower.as_str(), "c" | "capt" | "captain") {
            row.captain = true;
        } else if is_goalkeeper(&lower) {
            row.goalkeeper = true;
        } else if has_letters(&inner) {
            // "(Kiwior 71)" / "(Kiwior, 71')": a substitute who came on.
            let minute: Option<u32> = inner.split(|c: char| !c.is_ascii_digit()).rfind(|t| !t.is_empty()).and_then(|t| t.parse().ok());
            let name = clean_name(&inner.chars().filter(|c| !c.is_ascii_digit()).collect::<String>());
            if !name.is_empty() {
                extra.push(Row { name, starter: false, note: minute.map(|m| format!("came on {m}'")), ..Row::default() });
            }
        }
    }
    let s = s.trim();
    // A number in front ("10 Name", "1. Name", "#7 Name", "7 - Name") or behind ("Name 10").
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut name_words: &[&str] = &words;
    if let Some(first) = words.first()
        && let Some(n) = number_only(first)
    {
        row.shirt_number = row.shirt_number.or(Some(n));
        name_words = &words[1..];
        if name_words.first().is_some_and(|w| matches!(*w, "-" | "–" | "." | ":")) {
            name_words = &name_words[1..];
        }
    } else if let Some(last) = words.last()
        && words.len() > 1
        && let Some(n) = number_only(last.trim_end_matches('\''))
        && !last.ends_with('\'')
    {
        row.shirt_number = row.shirt_number.or(Some(n));
        name_words = &words[..words.len() - 1];
    }
    // Minute marks and trailing position codes are not part of the name.
    let kept: Vec<&str> = name_words.iter().copied().filter(|w| !(w.ends_with('\'') && w.trim_end_matches('\'').chars().all(|c| c.is_ascii_digit()))).collect();
    let mut kept = kept;
    if kept.len() > 1 && kept.last().is_some_and(|w| is_position(w)) {
        if kept.last().is_some_and(|w| is_goalkeeper(w)) {
            row.goalkeeper = true;
        }
        kept.pop();
    }
    row.name = clean_name(&kept.join(" "));
    let mut out = Vec::new();
    if !row.name.is_empty() {
        out.push(row);
    } else if row.shirt_number.is_some() {
        row.note = Some("no name".into());
        out.push(row);
    }
    out.extend(extra);
    out
}

/// Letters, spaces, `.`, `'`, `-`; no stray punctuation or emoji at the ends.
fn clean_name(s: &str) -> String {
    let kept: String = s.chars().filter(|c| c.is_alphabetic() || matches!(c, ' ' | '.' | '\'' | '’' | '-')).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    words.join(" ").trim_matches(['.', '-', ' ', '\'']).to_string()
}

fn notes(rows: &mut [Row]) {
    let mut seen = std::collections::HashMap::new();
    for r in rows.iter() {
        if let Some(n) = r.shirt_number {
            *seen.entry(n).or_insert(0) += 1;
        }
    }
    for r in rows.iter_mut() {
        if r.note.is_some() {
            continue;
        }
        r.note = match r.shirt_number {
            None => Some("no number".into()),
            Some(n) if seen[&n] > 1 => Some(format!("number {n} twice")),
            _ => None,
        };
    }
}

/// Line-up players from cleaned-up rows. Ids are `<side>-<name>`, so pasting the same team
/// again keeps them.
pub fn players(side: Side, rows: &[Row]) -> Vec<RosterPlayer> {
    let mut used = std::collections::HashSet::new();
    rows.iter()
        .filter(|r| !r.name.trim().is_empty())
        .map(|r| {
            let slug: String = r.name.to_lowercase().chars().map(fold).map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
            let slug = slug.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
            let mut id = format!("{}-{slug}", side.id());
            let mut k = 2;
            while !used.insert(id.clone()) {
                id = format!("{}-{slug}-{k}", side.id());
                k += 1;
            }
            RosterPlayer {
                id,
                shirt_number: r.shirt_number,
                match_name: r.name.trim().to_string(),
                position: if r.goalkeeper { "Goalkeeper".into() } else if r.starter { String::new() } else { "Substitute".into() },
                starter: r.starter,
                captain: r.captain,
                ..RosterPlayer::default()
            }
        })
        .collect()
}

/// Latin letters without their accents, for ids: é → e, ø → o, ß → s.
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'æ' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => 'i',
        'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'œ' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ß' => 's',
        'ť' | 'ţ' | 'þ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ž' | 'ź' | 'ż' => 'z',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Vec<(Option<u32>, String, bool)> {
        let g = parse(text);
        assert_eq!(g.len(), 1, "{g:?}");
        g[0].rows.iter().map(|r| (r.shirt_number, r.name.clone(), r.starter)).collect()
    }

    #[test]
    fn numbered_lists() {
        let rows = one("10 Mbappé\nVinícius Júnior (7)\n1. Courtois\n#5 Bellingham\n  - 14 – Tchouaméni\n");
        assert_eq!(rows, vec![(Some(10), "Mbappé".into(), true), (Some(7), "Vinícius Júnior".into(), true), (Some(1), "Courtois".into(), true), (Some(5), "Bellingham".into(), true), (Some(14), "Tchouaméni".into(), true)]);
        let g = parse("4 Saliba\n4 Gabriel");
        assert_eq!(g[0].rows[1].note.as_deref(), Some("number 4 twice"));
        let g = parse("Raya");
        assert_eq!(g[0].rows[0].note.as_deref(), Some("no number"));
    }

    #[test]
    fn tables() {
        let rows = one("No,Name,Pos\n1,David Raya,GK\n2,William Saliba,DF\nNumber\tPlayer\n7\tBukayo Saka\n");
        assert_eq!(rows, vec![(Some(1), "David Raya".into(), true), (Some(2), "William Saliba".into(), true), (Some(7), "Bukayo Saka".into(), true)]);
        assert!(parse("1,David Raya,GK")[0].rows[0].goalkeeper);
        let rows = one("Saka,7\nØdegaard;8");
        assert_eq!(rows, vec![(Some(7), "Saka".into(), true), (Some(8), "Ødegaard".into(), true)]);
    }

    #[test]
    fn broadcaster_style() {
        let text = "Arsenal (4-3-3): Raya; White, Saliba (Kiwior 71), Gabriel, Calafiori; Ødegaard (c), Rice, Merino; Saka, Havertz, Martinelli.\nSubs: Neto, Nwaneri, Trossard.\n\nReal Madrid: Courtois, Valverde, Rüdiger, Militão, Mendy; Tchouaméni, Camavinga, Bellingham; Mbappé, Vinícius Júnior, Rodrygo. Subs: Lunin, Modric";
        let g = parse(text);
        assert_eq!(g.len(), 2, "{g:#?}");
        assert_eq!((g[0].team.as_deref(), g[0].formation.as_deref()), (Some("Arsenal"), Some("4-3-3")));
        let names: Vec<&str> = g[0].rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Raya", "White", "Saliba", "Kiwior", "Gabriel", "Calafiori", "Ødegaard", "Rice", "Merino", "Saka", "Havertz", "Martinelli", "Neto", "Nwaneri", "Trossard"]);
        let kiwior = &g[0].rows[3];
        assert_eq!((kiwior.starter, kiwior.note.as_deref()), (false, Some("came on 71'")));
        assert!(g[0].rows[6].captain);
        assert_eq!(g[0].rows.iter().filter(|r| r.starter).count(), 11);
        assert_eq!(g[1].team.as_deref(), Some("Real Madrid"));
        assert_eq!(g[1].rows.iter().filter(|r| r.starter).count(), 11);
        assert_eq!(g[1].rows.iter().filter(|r| !r.starter).map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Lunin", "Modric"]);
    }

    #[test]
    fn long_lists_and_headings() {
        let text: String = (1..=16).map(|n| format!("{n} Player{}\n", char::from(b'A' + n as u8))).collect();
        let g = parse(&text);
        assert_eq!(g[0].rows.iter().filter(|r| r.starter).count(), 11, "the first eleven started");
        let g = parse("Starting XI:\n1 Raya\n2 Saliba\nBench:\n32 Neto");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].rows.iter().map(|r| r.starter).collect::<Vec<_>>(), [true, true, false]);
        let g = parse("12:30 kick-off\n1 Raya");
        assert!(g[0].team.is_none(), "a time is not a heading");
    }

    #[test]
    fn players_from_rows() {
        let rows = parse("1 Raya (GK)\n7 Saka\nSubs: 32 Neto\n9 Saka")[0].rows.clone();
        let p = players(Side::Home, &rows);
        assert_eq!(p.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["home-raya", "home-saka", "home-neto", "home-saka-2"]);
        assert_eq!(p[0].position, "Goalkeeper");
        assert_eq!((p[2].starter, p[2].position.as_str()), (false, "Substitute"));
        let p = players(Side::Away, &parse("10 César Palacios\n3 Ødegaard")[0].rows);
        assert_eq!(p.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["away-cesar-palacios", "away-odegaard"]);
    }
}
