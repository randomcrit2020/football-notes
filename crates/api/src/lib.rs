//! The app's command surface: the open project, models and rendering behind one `call`, served
//! over MCP (stdio and streamable HTTP) and a JSON HTTP API.

pub mod app;
pub mod catalog;
pub mod clip;
pub mod fetch;
mod export;
pub mod fonts;
pub mod gallery;
pub mod http;
pub mod matches;
pub mod camera;
pub mod mcp;
pub mod web;
pub mod players;

use std::sync::{Arc, Mutex};

pub use app::{ApiError, App, Config, ErrorKind, Image, Output};

/// The app shared between server tasks. Commands run one at a time.
pub type Shared = Arc<Mutex<App>>;

/// What an agent needs to know before calling the tools (sent as MCP server instructions and
/// returned by `GET /api`).
pub const INSTRUCTIONS: &str = r##"football-notes draws broadcast-style tactical markup on football frames: rings under players, name labels, pass and run arrows, zones, links, distances and spotlights, all in the pitch's perspective and drawn beneath the players.

Workflow: new_project {image} (also finds the camera) -> detect_players (ids, teams, pitch positions; the preview writes each id above its player) -> add_annotation for each drawing -> render {path} to write the PNG -> save_project. Every change can be undone (undo) and is kept only after save_project.

Clips (video): find_shot {video, frame} gives the camera shot around a frame; make_clip {video, from, to} makes it a project (slow: the models look at every frame), open_clip opens one made before. clip_frame {frame} moves through it; rings, labels and spotlights put on a player follow them (vision cones stay where they are drawn), and each point of a drawing with several points (arrow ends, link points, zone corners, distance ends, spotlight holes) that is on a player follows that player; follow_player {id, point: i} puts point i on the nearest player and {id, point: i, stop: true} leaves it on the pitch (clip_info lists the players followed and which drawings follow whom; follow_player changes it); a route painted behind a player is add_annotation {"type": "trail", "follow": [{"from": 0, "track": N}], "from": <frame>}; export_clip writes the MP4. Where the tracking lost a player (their id changes) or swapped two, track_candidates {track} suggests fixes and fix_track makes one (join, swap or split; undoable, saved in the project), which rebuilds the tracks and moves what follows them; retrack_clip re-runs the tracking on an older clip.

Coordinates: drawings use "space": "pitch" by default: metres with the origin at the centre spot, x along the length towards the right-hand goal of the frame, y across the pitch towards the far touchline. Each player's position is "pitch" in detect_players / list_detections: use it for ring centres, label targets and arrow ends. "space": "screen" uses frame pixels; pixel_to_pitch and pitch_to_pixel convert.

Layers: "under_players" (default: players stand in front of the drawing), "over_players", "top" (use top for name labels).

Examples:
- ring under a player: {"type": "ellipse", "center": [x, y], "style": {"color": "#F2C230", "width": 0.16}}
- text painted on the grass (as PRESS or 1v1): {"type": "label", "text": "PRESS", "target": [x, y], "on_grass": true, "grass_size": 2.4, "angle_deg": 0, "layer": "under_players", "style": {"text_color": "#FFFFFFD9", "shadow": false}}; target is the middle of the text, grass_size the letter height in metres, angle_deg the reading direction from +x (the right-hand goal) towards +y (the far touchline)
- vision cone (where a player looks or scans): {"type": "cone", "apex": [x, y], "direction": 30, "spread": 60, "length": 18, "fade": 0.75, "style": {"color": "#FFFFFF", "width": 0.1}}; direction in degrees from +x (the right-hand goal) towards +y (the far touchline), spread is the full opening angle, width the side lines (0: none), fade how much it fades by the far edge
- name label (broadcast style: text on an underline with a leader to the ring; "offset" in pixels moves it, negative x puts the text left of the player): {"type": "label", "text": "(10) K. Mbappe", "target": [x, y], "layer": "top", "offset": [-30, 62], "style": {"color": "#F2C230", "font": {"family": "Times New Roman", "size": 27, "weight": 400}}}. "frame": "box" draws a filled box instead.
- run: {"type": "arrow", "start": [x1, y1], "end": [x2, y2], "line": "dashed"}; pass: "line": "solid"; lofted pass: "lift": 4; dribble: "line": "wavy"; curve: "controls": [[x, y]]
- arrow width: "style": {"width": 0.15} narrow, 0.35 normal, 0.6 wide (metres); no head: "head": {"length": 0}; bigger head: "head": {"length": 4.5, "width": 4.5}
- zone: {"type": "zone", "points": [[x, y], ...], "style": {"fill": "#FFE14D55"}}
Change a drawing with update_annotation {id, patch} (a JSON merge patch, e.g. {"style": {"color": "#FF4040"}}).

Galleries (several screenshots for one article): new_gallery {path, title} -> set_house_style {styles: {"ellipse": {...}, "label": {...}}} so every picture looks alike -> add_entry {image | project | video + time, caption, alt} for each picture (it finds the camera and opens the entry; detect_players: true also finds the players) -> draw on the open entry with the commands above -> open_entry {id} to move to another picture (unsaved work is kept in memory) -> save_gallery -> export_gallery (numbered images, article.md, article.html, contact-sheet.png). gallery_info lists the entries and what each still needs; process_entries calibrates or detects many entries at once; copy_annotations repeats drawings on other entries at the same pitch spot; apply_house_style restyles existing drawings.

Match data and names: load_match {path} with any theanalyst_<matchId>_*.json links the match (teams, kit colours, line-ups) and sorts the players into the teams; or paste a line-up: parse_roster {text} -> check the rows -> set_roster {side: "home"|"away", name, players}. match_info lists each team's players by shirt number with their ids and label text. assign_player {id, roster_id} says who a detection is; label_player {id} then adds a name label written with the label template (default "({shirtNumber}) {matchName}"; set_label_template changes it and rewrites those labels). In a gallery, "scope": "gallery" links the match to every picture, and set_house_style {label_template} sets the gallery's template.

Fonts: name any installed font or Google Fonts family in a style ("font": {"family": "Barlow Condensed"}); a Google Font is downloaded once on first use and cached. render lists fonts_missing when a family could not be found.
Camera: camera_info shows how the camera fits (keypoints, lines, error); when a pitch line is slightly off, adjust_camera {edits: [{op: "pin", marking: "Near touchline", at: [x, y]}, …]} drags it onto the real one, or move_point moves a keypoint; reset_all goes back to the automatic fit.
Web: export_web writes the picture as a web page (frame, SVG drawing layers, players cut out, labels as real text in their Google Font); export_web {path: "x.html"} makes one self-contained file. export_gallery {web: true} adds a page per entry and article-web.html."##;
