//! Google Fonts by name. A drawing's style names a font family; when no installed font has that
//! name, the family is downloaded once from the google/fonts repository on GitHub into a cache
//! folder, and from then on loaded from there (also offline).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use std::time::Duration;

use crate::app::{ApiError, ErrorKind, failed};

const REPO: &str = "https://raw.githubusercontent.com/google/fonts/main";
/// The repository's licence folders.
const LICENCES: [&str; 3] = ["ofl", "apache", "ufl"];

/// Where downloaded fonts live: `FOOTBALL_NOTES_FONTS`, else the user's cache folder.
pub fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("FOOTBALL_NOTES_FONTS") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })))
        .unwrap_or_else(std::env::temp_dir);
    base.join("football-notes").join("fonts")
}

/// System fonts plus the downloaded ones.
pub fn load() -> football_notes_render::Fonts {
    football_notes_render::Fonts::system()
}

/// Generic names that are never downloaded.
const GENERIC: [&str; 6] = ["sans-serif", "serif", "monospace", "cursive", "fantasy", "system-ui"];

/// Every family named by a `"font": {"family": …}` inside `v` (drawings, house styles).
pub fn families_in(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(f) = m.get("font").and_then(|f| f.get("family")).and_then(Value::as_str) {
                let f = f.trim();
                if !f.is_empty() && !GENERIC.contains(&f.to_lowercase().as_str()) {
                    out.insert(f.to_string());
                }
            }
            m.values().for_each(|x| families_in(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| families_in(x, out)),
        _ => {}
    }
}

/// Loads `family` from the cache folder if it was downloaded (by this or another process).
pub fn load_cached(fonts: &mut football_notes_render::Fonts, family: &str) -> bool {
    let dir = cache_dir().join(slug(family));
    if dir.join("METADATA.pb").is_file() {
        fonts.load_dir(&dir);
        return fonts.has_family(family);
    }
    false
}

/// Makes the families available: installed or cached ones as they are, others downloaded from
/// Google Fonts. Each family is tried once per `tried`; failures (no such family, offline) land
/// in `problems`, and the text then uses a fallback font.
pub fn ensure(fonts: &mut football_notes_render::Fonts, families: &BTreeSet<String>, tried: &mut HashSet<String>, problems: &mut BTreeMap<String, String>) {
    for family in families {
        if fonts.has_family(family) || !tried.insert(slug(family)) {
            continue;
        }
        if load_cached(fonts, family) {
            continue;
        }
        match install(family, &cache_dir()) {
            Ok(got) => {
                fonts.load_dir(&got.dir);
                if !fonts.has_family(family) {
                    problems.insert(family.clone(), format!("downloaded {}, but its fonts are named {:?}", got.family, got.family));
                }
            }
            Err(e) => {
                problems.insert(family.clone(), e.message);
            }
        }
    }
}

/// The repository's folder name for a family: "Barlow Condensed" → "barlowcondensed".
/// The Google Fonts families in the cache, sorted.
pub fn downloaded() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(cache_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("METADATA.pb")).ok())
        .filter_map(|t| parse_metadata(&t).0)
        .collect();
    out.sort();
    out
}

pub fn slug(family: &str) -> String {
    family.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

/// From a family's `METADATA.pb`: its name and font files.
pub fn parse_metadata(text: &str) -> (Option<String>, Vec<String>) {
    let value = |line: &str, key: &str| -> Option<String> {
        let rest = line.trim().strip_prefix(key)?.trim_start().strip_prefix(':')?.trim();
        Some(rest.trim_matches('"').to_string())
    };
    let mut name = None;
    let mut files = Vec::new();
    for line in text.lines() {
        // The family name is the first top-level `name:`; fonts { name: … } repeat it.
        if name.is_none() && !line.starts_with(' ') {
            name = value(line, "name");
        }
        if let Some(f) = value(line, "filename")
            && !files.contains(&f)
            && !f.contains(['/', '\\'])
            && !f.contains("..")
        {
            files.push(f);
        }
    }
    (name, files)
}

/// What a downloaded family offers: (italic, weight) faces, and the weight axis of a variable font.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Faces {
    pub name: String,
    pub faces: Vec<(bool, u16)>,
    pub wght: Option<(u16, u16)>,
}

pub fn parse_faces(text: &str) -> Faces {
    let mut out = Faces::default();
    let (mut style, mut weight, mut tag, mut min) = (None::<bool>, None::<u16>, None::<String>, None::<f32>);
    for line in text.lines() {
        let t = line.trim();
        let Some((k, v)) = t.split_once(':') else {
            if t == "}" {
                if let (Some(s), Some(w)) = (style.take(), weight.take()) {
                    out.faces.push((s, w));
                }
                tag = None;
                min = None;
            }
            continue;
        };
        let v = v.trim().trim_matches('"');
        match k.trim() {
            "name" if out.name.is_empty() && !line.starts_with(' ') => out.name = v.to_string(),
            "style" => style = Some(v == "italic"),
            "weight" => weight = v.parse().ok(),
            "tag" => tag = Some(v.to_string()),
            "min_value" => min = v.parse().ok(),
            "max_value" if tag.as_deref() == Some("wght") => {
                if let (Some(lo), Ok(hi)) = (min, v.parse::<f32>()) {
                    out.wght = Some((lo as u16, hi as u16));
                }
            }
            _ => {}
        }
    }
    out.faces.sort();
    out.faces.dedup();
    out
}

/// The faces of a family downloaded into the cache (`None`: not a downloaded Google Font).
pub fn cached_faces(family: &str) -> Option<Faces> {
    let text = std::fs::read_to_string(cache_dir().join(slug(family)).join("METADATA.pb")).ok()?;
    Some(parse_faces(&text))
}

/// A Google Fonts stylesheet URL for one family, asking for faces it has: the used weights (the
/// nearest it offers, or the axis range of a variable font).
pub fn css_url(f: &Faces, used: &[(bool, u16)]) -> String {
    let italic = used.iter().any(|u| u.0) && f.faces.iter().any(|x| x.0);
    let mut tuples: Vec<(bool, String)> = Vec::new();
    for ital in [false, true] {
        if ital && !italic {
            continue;
        }
        match f.wght {
            Some((lo, hi)) => tuples.push((ital, format!("{lo}..{hi}"))),
            None => {
                for u in used.iter().filter(|u| u.0 == ital || !italic) {
                    let have: Vec<u16> = f.faces.iter().filter(|x| x.0 == ital).map(|x| x.1).collect();
                    if let Some(w) = have.iter().min_by_key(|w| (**w as i32 - u.1 as i32).abs()) {
                        tuples.push((ital, w.to_string()));
                    }
                }
            }
        }
    }
    tuples.sort_by_key(|(i, w)| (*i, w.split("..").next().and_then(|x| x.parse::<u16>().ok()).unwrap_or(0)));
    tuples.dedup();
    let family = f.name.replace(' ', "+");
    let spec = if italic {
        format!("ital,wght@{}", tuples.iter().map(|(i, w)| format!("{},{w}", *i as u8)).collect::<Vec<_>>().join(";"))
    } else {
        format!("wght@{}", tuples.iter().map(|(_, w)| w.clone()).collect::<Vec<_>>().join(";"))
    };
    format!("https://fonts.googleapis.com/css2?family={family}:{spec}&display=swap")
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(Duration::from_secs(60))).http_status_as_error(false).build().into()
}

fn get(agent: &ureq::Agent, url: &str) -> Result<Option<Vec<u8>>, ApiError> {
    let mut resp = agent.get(url).call().map_err(|e| failed(format!("downloading {url}: {e}")))?;
    match resp.status().as_u16() {
        200 => resp.body_mut().with_config().limit(64 << 20).read_to_vec().map(Some).map_err(|e| failed(format!("downloading {url}: {e}"))),
        404 => Ok(None),
        s => Err(failed(format!("downloading {url}: HTTP {s}"))),
    }
}

/// What `install` did.
pub struct Installed {
    pub family: String,
    pub dir: PathBuf,
    pub files: Vec<String>,
    pub already: bool,
}

/// Downloads a Google Fonts family (and its licence) into `cache/<slug>/`. A family already
/// there is not downloaded again.
pub fn install(family: &str, cache: &Path) -> Result<Installed, ApiError> {
    let slug = slug(family);
    if slug.is_empty() {
        return Err(ApiError::new(ErrorKind::BadArguments, "give a font family name, e.g. \"Barlow Condensed\""));
    }
    let dir = cache.join(&slug);
    let marker = dir.join("METADATA.pb");
    if let Ok(text) = std::fs::read_to_string(&marker) {
        let (name, files) = parse_metadata(&text);
        if !files.is_empty() && files.iter().all(|f| dir.join(f).is_file()) {
            return Ok(Installed { family: name.unwrap_or_else(|| family.to_string()), dir, files, already: true });
        }
    }
    let agent = agent();
    let mut found = None;
    for licence in LICENCES {
        if let Some(bytes) = get(&agent, &format!("{REPO}/{licence}/{slug}/METADATA.pb"))? {
            found = Some((licence, String::from_utf8_lossy(&bytes).into_owned()));
            break;
        }
    }
    let (licence, metadata) = found.ok_or_else(|| ApiError::new(ErrorKind::NotFound, format!("no Google Fonts family called {family:?} (looked for {slug} in google/fonts)")))?;
    let (name, files) = parse_metadata(&metadata);
    if files.is_empty() {
        return Err(failed(format!("{family}: the family lists no font files")));
    }
    std::fs::create_dir_all(&dir).map_err(|e| failed(format!("creating {}: {e}", dir.display())))?;
    for f in &files {
        let bytes = get(&agent, &format!("{REPO}/{licence}/{slug}/{}", url_path(f)))?.ok_or_else(|| failed(format!("{family}: {f} is missing from google/fonts")))?;
        std::fs::write(dir.join(f), bytes).map_err(|e| failed(format!("writing {}: {e}", dir.join(f).display())))?;
    }
    let licence_file = match licence {
        "ofl" => "OFL.txt",
        "ufl" => "UFL.txt",
        _ => "LICENSE.txt",
    };
    if let Some(text) = get(&agent, &format!("{REPO}/{licence}/{slug}/{licence_file}"))? {
        let _ = std::fs::write(dir.join(licence_file), text);
    }
    // Written last: its presence means the family is complete.
    std::fs::write(&marker, metadata).map_err(|e| failed(format!("writing {}: {e}", marker.display())))?;
    Ok(Installed { family: name.unwrap_or_else(|| family.to_string()), dir, files, already: false })
}

/// `Inter[opsz,wght].ttf` → `Inter%5Bopsz,wght%5D.ttf`.
fn url_path(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '[' => "%5B".to_string(),
            ']' => "%5D".to_string(),
            ' ' => "%20".to_string(),
            c => c.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata() {
        let text = "name: \"Barlow Condensed\"\ndesigner: \"Jeremy Tribby\"\nfonts {\n  name: \"Barlow Condensed\"\n  style: \"normal\"\n  weight: 400\n  filename: \"BarlowCondensed-Regular.ttf\"\n}\nfonts {\n  name: \"Barlow Condensed\"\n  filename: \"BarlowCondensed-Bold.ttf\"\n}\nfonts {\n  filename: \"../evil.ttf\"\n}\n";
        let (name, files) = parse_metadata(text);
        assert_eq!(name.as_deref(), Some("Barlow Condensed"));
        assert_eq!(files, ["BarlowCondensed-Regular.ttf", "BarlowCondensed-Bold.ttf"]);
        assert_eq!(slug("Barlow Condensed"), "barlowcondensed");
        assert_eq!(slug("M PLUS 1p"), "mplus1p");
        assert_eq!(url_path("Inter[opsz,wght].ttf"), "Inter%5Bopsz,wght%5D.ttf");
    }

    #[test]
    fn stylesheet_urls() {
        let stat = parse_faces("name: \"Bebas Neue\"\nfonts {\n  name: \"Bebas Neue\"\n  style: \"normal\"\n  weight: 400\n  filename: \"BebasNeue-Regular.ttf\"\n}\n");
        assert_eq!(stat.faces, [(false, 400)]);
        assert_eq!(css_url(&stat, &[(false, 700)]), "https://fonts.googleapis.com/css2?family=Bebas+Neue:wght@400&display=swap", "a weight it has");
        let var = parse_faces("name: \"Oswald\"\nfonts {\n  name: \"Oswald\"\n  style: \"normal\"\n  weight: 400\n  filename: \"Oswald[wght].ttf\"\n}\naxes {\n  tag: \"wght\"\n  min_value: 200.0\n  max_value: 700.0\n}\n");
        assert_eq!(var.wght, Some((200, 700)));
        assert_eq!(css_url(&var, &[(false, 700), (false, 400)]), "https://fonts.googleapis.com/css2?family=Oswald:wght@200..700&display=swap");
        let both = Faces { name: "Barlow Condensed".into(), faces: vec![(false, 400), (false, 700), (true, 400), (true, 700)], wght: None };
        assert_eq!(css_url(&both, &[(false, 700), (true, 400)]), "https://fonts.googleapis.com/css2?family=Barlow+Condensed:ital,wght@0,700;1,400&display=swap");
    }

    /// Downloads a real family; run with `cargo test -p football-notes-api -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn downloads_a_family() {
        let cache = std::env::temp_dir().join(format!("fnotes-fonts-{}", std::process::id()));
        let got = install("Barlow Condensed", &cache).unwrap();
        assert_eq!(got.family, "Barlow Condensed");
        assert!(!got.already && got.files.len() >= 2);
        assert!(install("barlow condensed", &cache).unwrap().already);
        assert!(matches!(install("No Such Font Family Xyz", &cache), Err(e) if e.kind == ErrorKind::NotFound));
        let _ = std::fs::remove_dir_all(&cache);
    }
}
