# football-notes — design plan

Status: 2026-12-13. M0–M5 are implemented (see the results under §11).

football-notes is a desktop app for marking up football broadcast frames. The drawings follow the pitch's perspective: arrows, player ellipses, zones, lines and labels lie on the grass, and players stand in front of them. Every function can also be called from an API (MCP and HTTP), so agents can produce the same markups.

It is free and open source under AGPL-3.0, and is distributed through GitHub only (crates are never published to crates.io).

---

## 1. Goals and non-goals

### v1 (single frame)

- Open an **image**, or a **video file**. For video, scrub to any frame and freeze it.
- **Automatic pitch calibration.** Detect pitch keypoints and lines, then compute the homography and the full camera (position, rotation, focal length).
- **Automatic players.** Detect players, goalkeepers, referees and the ball, with rough per-player masks. Split players into teams by shirt colour, using the kit colours from the match data. The user can correct any assignment on a frame.
- **Perspective-correct drawings** (see §6): arrows, ellipses, zones, links between players, distance labels, text labels, a spotlight effect and freehand.
- **Occlusion.** Each drawing sits either under the players or over them. This is a per-drawing option.
- **Match data.** Load TheAnalyst/Opta JSON files to get lineups and kit colours. Rosters can also be pasted as text and cleaned up.
- **Export:** a PNG at source resolution, and an HTML/SVG bundle that draws the markup over the image exactly (for blogs). The HTML version loads Google Fonts.
- **Gallery** (see §8): many frames worked on together, such as every screenshot of a blog article. Frames are kept in order with captions, share one house style and match data, and export together as numbered images plus a ready-to-paste article snippet.
- **API-first.** Every GUI action is a command. The same commands are available through MCP (stdio), HTTP and a CLI.
- **Platforms:** Windows first. The code must stay Linux-compatible, but no Linux binaries are built.

### v2 (video and data)

- Player tracking, drawings that follow a player, player runs drawn on the grass, and animated video export.
- Drawing shots and passes from Opta event data. Shot end points go into the goal mouth using the goal-mouth Y/Z values (qualifiers 102/103).
- Optional fine-tuning of the detector on football data.

### Non-goals

- Close-ups and frames without a visible pitch. The app detects these and refuses to calibrate.
- Measuring real heights. Arcs are raised by hand. Camera calibration is used only to draw vertical elements correctly.
- Downloading match data. The user opens the files themselves.

---

## 2. Decisions so far

| Topic | Decision |
|---|---|
| Language | Rust. Python only for one-time model export scripts, run with **uv**. |
| GUI | **Rune** (github.com/anomalyco/rune), pinned to one `dev` revision. Kept behind a thin crate so it can be replaced. Gate: the 2-day proof of concept in M0. |
| Inference | ONNX Runtime through the `ort` crate. CUDA on NVIDIA (needs CUDA 12.8 or newer for the Blackwell RTX 50 series), DirectML as fallback, CPU last. |
| Pitch model | **PnLCalib** only. No fallback model: frames it cannot calibrate return `PitchNotFound`. |
| Player model | Stock **Ultralytics YOLO26-seg** (AGPL). Optional fine-tune later. |
| Masks | **SAM 2.1-tiny**, prompted with each player's box. MobileSAM as the fast fallback. "Rough" quality is acceptable. |
| Team colours | Lab colours and CIEDE2000 distance against the kit hex colours from match data, with a per-frame manual override. |
| Rendering | The core composites with **tiny-skia** (CPU). The GUI shows the result and draws live previews. |
| Video I/O | The `ffmpeg` command-line tool as a subprocess (it must be on PATH). |
| Licence | AGPL-3.0. Model credits are listed in §12. |
| Coordinates | Internally metres. Provider systems (Opta, StatsBomb, Wyscout, Tracab, Metrica…) are converted at the API boundary. |

---

## 3. Architecture

```
football-notes/
  Cargo.toml                 workspace; every crate has publish = false
  crates/
    core/      data model, project and gallery files, command set, undo/redo, geometry
               (pitch templates, camera, projection, curves, coordinate systems)
    api/       the open gallery/project, models and rendering behind one `App::call`;
               MCP and HTTP servers
    vision/    ort inference: pitch calibration, players, masks, team colours
    render/    tiny-skia compositor, perspective shapes, text, SVG/HTML export
    media/     image loading, video probe/seek/frame grab via ffmpeg
    data/      TheAnalyst/Opta parsers, rosters, kits, roster paste parser
  apps/
    gui/       Rune app. Sends core commands and never holds state of its own.
    cli/       `football-notes` binary: `mcp` (stdio), `serve` (HTTP), `render`, batch jobs
  tools/
    export/    uv project: scripts that convert model weights to ONNX
  scripts/     cut-samples.ps1 and other developer helpers
  models.toml  model manifest (URL, sha256, licence, input size); committed
  models/      downloaded or exported ONNX files (git-ignored)
  samples/     broadcast clips and frames for testing (git-ignored, copyrighted)
  docs/
```

Rules:

- **`core` knows nothing about Rune, ort or ffmpeg.** All state changes go through `core::Command`, which can be serialised and undone, and is described by a JSON schema (`schemars`).
- **One command set, four front ends.** The GUI, MCP, HTTP and CLI all call `core::dispatch(Command) -> Result<Response>`. If an action can't be done through the API, it isn't finished.
- **One rendering path.** The GUI's final image, PNG export and MCP previews all come from the same `render` crate. While the user drags, the GUI draws a live preview with Rune's `canvas`, then replaces it with the core's render.
- **Inference runs off the UI thread.** Results come back as commands (`SetCalibration`, `SetDetections`) through Rune's `AppHandle::update`.

---

## 4. Vision pipeline

### 4.1 Pitch calibration: PnLCalib (primary)

- Repo: github.com/mguti97/PnLCalib. Code is GPL-2.0-or-later; weights are CC BY 4.0 (from GitHub Releases v1.0.0).
- Two HRNetV2-W48 heatmap networks at 540×960: one for 57+1 keypoints, one for 23+1 lines. The lines include the goal posts and crossbars.
- Steps:
  1. Export both networks to ONNX (FP16) with `tools/export`.
  2. **Reimplement the post-processing in pure Rust**, using `nalgebra` plus a Levenberg–Marquardt crate (no OpenCV dependency):
     - heatmap peak decoding (max-pool with thresholds of about 0.34 for keypoints and 0.79 for lines);
     - keypoint completion from line intersections, circle tangent points and quarter points;
     - RANSAC homography, swept over several thresholds;
     - camera initialisation (focal length from the homography, principal point at the image centre);
     - PnP refinement, then refinement against the detected lines.
  3. Output a `Calibration`: the homography, the camera P (3×4), the focal length, the reprojection RMSE, the inlier count and a confidence.
- Quality gate: fewer than 4 inliers or an RMSE above a threshold means `PitchNotFound`, and the app draws no perspective.
- Left/right ambiguity: use PnLCalib's line-angle relabelling, plus the main-camera prior (the camera is on the near touchline).
- Hard frames: reuse the camera position solved from good frames of the same clip, and solve only pan, tilt and focal length (v1.1).
- The goal mouth comes directly from P: points (±52.5, y, z), with |y| ≤ 3.66 m and 0 ≤ z ≤ 2.44 m.

### 4.2 Players, masks, teams

1. **Detection:** YOLO26-seg (COCO), keeping `person` and `sports ball`, at 1280 px. Its output head needs no NMS. A tiled second pass looks for the ball only, keeping the single best hit. Detections outside the pitch area (the grass mask plus the calibration hull) are dropped.
2. **Masks:** SAM 2.1-tiny. The encoder runs once per frame (two 1080² tiles for distant players). Each detection box becomes a prompt (two points, labels 2 and 3), all decoded in one batch, with the logits thresholded at 0. YOLO's own masks are the fallback.
3. **Teams:**
   - Take the torso region (the upper 15–55% of the mask) and drop grass, skin and extreme pixels.
   - Compute the dominant colour in Lab and score it with CIEDE2000 against the kit hex colours.
   - Refit the reference colours to each frame to absorb white-balance shifts.
   - Flag low-margin players for a one-click fix.
   - With no kit data: KMeans with k=2, matched to the teams by the user.
4. **Roles:** goalkeeper and referee come from colour. Each role has its own colour set, so they never land in an outfield cluster.

### 4.3 Model management

- Each model in `models.toml` has: id, URL (GitHub Releases / Hugging Face), sha256, licence, credit line, input size and runtime provider hints.
- The first run downloads the default models (roughly 600–800 MB) into `models/`.
- `tools/export` (uv) reproduces every ONNX file from the original checkpoints, so the release assets can be checked.

---

## 5. Coordinates and pitch

- **Canonical frame:** metres. Origin at the pitch centre, x along the length (towards the right goal of the calibrated view), y across the width, z up.
- **Pitch size:** 105×68 m by default, editable per project. The markings (penalty area, goal area, circle, spots) always have their fixed sizes.
- **Provider systems:** Opta (0–100 on both axes), StatsBomb (120×80), Wyscout (0–100), Tracab (cm, origin at the centre), Metrica (0–1), Sportec and SkillCorner.
  - Conversion is piecewise linear between the pitch markings, because Opta-style systems don't scale evenly against metres. Follow kloppy's approach, and check its licence before porting any code.
- **Attacking direction:** a per-frame switch ("home attacks ←/→"). Provider coordinates are relative to the attacking team.
- **Opta goal mouth:** commonly cited values are posts at Y 45.2/54.8 and the crossbar at Z ≈ 38. **These are unverified; check them against Opta's documentation before v2.**

---

## 6. Drawings

### 6.1 Types (v1)

| Type | Notes |
|---|---|
| Arrow | Straight or bendable (Bézier control points on the pitch plane). Styles: pass (solid), run (dashed), dribble (wavy), shot (an arc raised by hand). |
| Player ellipse | A ring of real radius on the grass at the player's foot point. Optional glow and fill. |
| Zone | Polygon or rectangle on the grass, with fill alpha and outline. |
| Link | A line between players or points (back line, passing lane). |
| Distance label | Measures in metres between two pitch points. |
| Text label | Either fixed to the screen (the "(10) K. Mbappé" style: text on an underline with a leader from the player's ring, or a filled box), or painted on the grass in perspective. A per-label option. |
| Spotlight | Dims everything outside one or more ellipses or zones. |
| Freehand | Screen-space or pitch-space stroke. |

### 6.2 Perspective arrows

- **Shaft:** a ribbon on the pitch plane with a real width in metres, so it narrows with distance. Optional taper, outline, soft shadow on the grass, and a tail that fades out.
- **Arrowhead:** a polygon in 3D at the arrow tip, with a **roll** setting: 0° lies flat on the grass, 90° stands upright (perpendicular to the pitch), any value between is allowed. Projected with the camera P.
- **Lift:** any arrow can be pushed up by hand. Its height profile is a smooth bump scaled by a "lift" value in metres, so shots and lofted passes rise. Used with the camera when available.
- **Dashes and waves** are generated in pitch space, so their spacing also follows the perspective.

### 6.3 Shared drawing properties

- `space`: `pitch` | `screen`
- `layer`: `under_players` | `over_players` | `top`
- `style` (colour, width, dash, opacity, shadow, font), from a theme preset or overridden per drawing
- `anchor`: a fixed point, or attached to a detected player id (in v2 it follows the track)

### 6.4 Layer stack (GUI and export)

1. Frame
2. `under_players` drawings
3. Player cutout: the frame pixels, opaque only where the mask says "player"
4. `over_players` drawings
5. `top` drawings (screen labels, UI)

### 6.5 Labels and fonts

- Name template is configurable per theme. Default: `({shirtNumber}) {matchName}`.
- Fonts are named, not installed: a style says `"font": {"family": "Barlow Condensed"}`. An installed font of that name is used; otherwise the family is downloaded once from the google/fonts repository (OFL/Apache/UFL, with its licence file) into the font cache (`%LOCALAPPDATA%\football-notes\fonts`, `~/.cache/football-notes/fonts`, or `FOOTBALL_NOTES_FONTS`) and loaded from there afterwards, also offline. Rendering uses the same font file; variable fonts are set to the asked-for weight.
- The HTML export loads the same font from Google Fonts. The SVG keeps labels as real text (searchable); converting text to outlines is an option for pixel-perfect output.

---

## 7. Match data

- Open any `theanalyst_<matchId>_*.json`. The app finds the related files with the same match id in that folder:
  - `_match.json`: teams, `liveData.lineUp[]` (formation; each player's `matchName`, `shirtNumber`, `position`, `positionSide`, `formationPlace`), substitutions, goals, cards.
  - `_matchstats.json`: `liveData.lineUp[].kit` with `colour1`/`colour2` hex and home/away type. This feeds the team-colour priors.
  - `_matchevent.json`: events with x/y and qualifiers (102/103 are the goal-mouth Y/Z). Used in v2.
  - `_matchexpectedgoals.json`, `_passmatrix.json`, `_matchstream.json`: kept for later features.
- **Roster paste parser:** accepts lines like `10 Mbappé`, `Mbappé (10)` or `1. Raya` and CSV or tab-separated text. Shows a cleanup table to fix rows before saving.
- **Player picker:** click a detected player to open a list of that team's players, sorted by shirt number, with search. Substitutes are included.
- Each frame links to one match. A Match of the Day recording covers several matches, so the link is per frame.

---

## 8. Project file and exports

### Project file (`*.fnotes.json`)

```jsonc
{
  "version": 1,
  "media": { "path": "…/clip.mkv", "kind": "video", "frame_time": 12.34 },   // referenced, not embedded
  "pitch": { "length": 105.0, "width": 68.0 },
  "calibration": { "model": "pnlcalib", "image_size": [1920, 1080], "camera": {...}, "rms_error": 4.9 },
  "match": { "source": "theanalyst", "match_id": "5b7x…", "attacking": { "home": "left" } },
  "teams": [{ "id": "home", "kit": ["#66CCFF", "#FFFFFF"] }, { "id": "away", "kit": ["#000000"] }],
  "detections": [{ "id": "p7", "class": "player", "bbox": [...], "foot": [x, y], "team": "home", "roster_id": "…", "mask": "rle:…" }],
  "annotations": [{ "id": "a1", "type": "arrow", "space": "pitch", "layer": "under_players",
                    "start": [x, y], "end": [x, y], "controls": [[x, y]], "line": "solid", "lift": 0.0,
                    "head": { "roll_deg": 90 }, "style": { "color": "#FFFFFF", "width": 0.35 } }],
  "theme": "classic"
}
```

### Gallery file (`*.fnotes-gallery.json`)

A gallery groups the frames of one piece of work, for example all screenshots of a blog article. Each frame stays an ordinary project file, so everything that works on one frame (the GUI editor, the CLI, the API) still works. The gallery adds the order, captions, a shared house style and gallery-wide export.

```jsonc
{
  "version": 1,
  "title": "How Arsenal pressed Real Madrid",
  "entries": [
    { "id": "g1", "project": "frames/01-press-trigger.fnotes.json", "slug": "press-trigger",
      "caption": "Rice jumps on the pass into Valverde.", "alt": "Arsenal players closing down …" },
    { "id": "g2", "project": "frames/02-trap.fnotes.json", "slug": "trap", "caption": "…", "alt": "…" }
  ],
  "house": {                          // house style: what a new drawing in any entry starts with
    "theme": "classic",
    "styles": { "all":     { "shadow": false },                     // every type, then the type's own
                "ellipse": { "color": "#F2C230", "width": 0.16 },
                "label":   { "color": "#F2C230", "font": { "family": "Times New Roman", "size": 27, "weight": 400 } },
                "arrow":   { "width": 0.25 } },
    "teams": [{ "id": "home", "kit": ["#EF0107"] }, { "id": "away", "kit": ["#FFFFFF"] }]
    // M7: "match": { "source": "theanalyst", "match_id": "5b7x…" }, entries may override
  },
  "export": { "format": "webp", "max_width": 1600, "quality": 90, "dir": "export" }
}
```

- **Layout on disk:** a gallery is a folder. It holds the gallery file, a `frames/` folder with one project per entry, and the export folder. Paths inside are relative, so the folder can be moved or zipped as a whole. Frames added from images or videos outside the folder stay referenced by absolute path (footage is never copied); "Collect files" copies them in when the user wants a self-contained folder.
- **Adding entries:** images (drag and drop, paste from the clipboard, a file picker), the current frame of an open video (scrub, then "Add to gallery", repeatable to grab many moments from one clip), or existing projects. New entries can be calibrated and get players detected automatically, as a background batch.
- **House style:** a new drawing takes its type's default style from the gallery. "Apply house style" restyles chosen drawings, or every drawing in every entry, so changing the label font for an article is one action. Teams, kits and the match link set at gallery level fill in entries that don't set their own.
- **Copy between entries:** drawings are stored in pitch metres, so copying them to another frame of the same match keeps them on the same spot of the pitch (useful for before/after shots). Screen-space drawings copy with their pixel positions scaled.
- **Undo:** each entry keeps its own undo history; gallery edits (order, captions, adding and removing entries) have a separate one.

### Exports

- **PNG:** source resolution. The same render is used for MCP previews.
- **Web bundle:**
  - `frame.webp` (the frame)
  - `cutout.webp` (the transparent player layer)
  - `under.svg` and `over.svg` (the drawing layers)
  - `index.html` (a small script that stacks the layers and loads Google Fonts)

  The SVG `viewBox` uses image pixels, so the layers scale with the image. Perspective is already flattened into ordinary shapes, so the browser needs no 3D. A single self-contained HTML file is an option.
- **Analytics JSON:** drawing and player positions in the chosen provider coordinates.
- **Gallery export:** one image per entry in gallery order, named `01-press-trigger.webp`, `02-trap.webp`, … (PNG, JPEG or WebP; optional maximum width for the web). It also writes:
  - `article.md` and `article.html`: one `<figure>` per entry with the image, its alt text and caption, ready to paste into a blog post;
  - `contact-sheet.png`: all entries on one page with their numbers and captions, for review;
  - optionally each entry's web bundle (M8).

  Re-exporting overwrites only files that changed, and entries can be exported singly.

---

## 9. API

- **Commands** (illustrative): `project.open/save`, `media.open`, `media.seek`, `frame.freeze`, `calibration.detect/get/set_pitch_size`, `players.detect/list/assign/set_team`, `teams.set_kit`, `match.load(path)`, `roster.parse_text`, `annotation.add/update/delete/list`, `theme.get/set`, `coords.convert`, `render.preview`, `export.png/web/analytics`, `history.undo/redo`.
- **MCP (stdio):** `football-notes mcp` runs headless with no window. Every command is a tool, generated from the command schema. Commands that change the image return a PNG preview as MCP image content.
- **HTTP:** `football-notes serve`, or the GUI with `--api <port>`, exposes the same commands as JSON over HTTP. An agent can then drive the open GUI live.
- **Gallery commands:** `new_gallery`, `open_gallery`, `save_gallery`, `gallery_info`, `add_entry` (an image, a project, or a video and time; optional caption and position), `remove_entry`, `move_entry`, `set_caption` (caption, alt text, slug), `open_entry` (makes an entry the current project, so every single-frame command acts on it), `set_house_style`, `apply_house_style`, `copy_annotations` (between entries), `process_entries` (calibrate and/or detect players in many entries), `export_gallery`. An agent can then produce all the screenshots of an article in one session.
- **CLI:** `football-notes render project.fnotes.json -o out.png`, `football-notes export-gallery article.fnotes-gallery.json`, and batch jobs.
- MCP crate: `rmcp`. HTTP: `axum` on tokio, in its own thread.

---

## 10. GUI (Rune)

- **Layout:**
  - Left: tools (drawing types).
  - Centre: viewport with zoom/pan.
  - Right: inspector (style, layer, space, roll, lift, label template).
  - Video: while a video is open, the frame picker takes the middle (see the video view below).
  - Panels: Players/Roster and Match.
- **Gallery view:** a grid of rendered thumbnails in article order.
  - Drag to reorder. Caption and alt text are edited under each thumbnail.
  - Badges show entries that need attention: not calibrated, players not detected, unsure team assignments, drawings skipped, unsaved changes.
  - Double-click opens the entry in the editor. Multi-select allows batch calibrate/detect, apply house style, export selected and delete.
- **Video view:** the frame as large as the window allows; a timeline for the whole video and a fine one for the minute around the current moment (a 90-minute match on one bar is several seconds a pixel); frame, second, 10-second and minute steps on buttons and arrow keys; a "go to" box; taken moments listed and marked on the timeline. Frames stream from one long-lived ffmpeg per video with a frame cache (see M6 results).
- **Filmstrip:** while editing an entry of a gallery, a strip of thumbnails along the bottom jumps between entries (also Page Up/Page Down), so a set of screenshots can be marked up one after another without leaving the editor.
- **Viewport:** a `Pixels` element showing the core's composite (updated with `set_shared`), a `canvas` overlay for live drag previews, and the player cutout layer above the "under players" previews, so occlusion is visible while dragging.
- **Interaction:** pointer positions map to image pixels (`SurfaceFit::source_point`), then to the pitch through the inverse homography. Hit-testing on drawings happens in core geometry.
- **Rune risk controls:** pin one revision; keep all GUI code inside `apps/gui`; copy Rune's required `[patch.crates-io]` forks into the workspace; the core never depends on Rune's wgpu.

---

## 11. Milestones

| # | Milestone | Done when |
|---|---|---|
| M0 | **Setup and gates** | Workspace skeleton, `models.toml`, `scripts/cut-samples.ps1` produces about 10 still frames and 3 short clips from the Match of the Day recording into `samples/`. **Rune proof of concept:** 1080p frames at 50 fps through `Pixels`, a dashed Bézier following the mouse, one HTTP call, one headless `--snap` test. **ort proof of concept:** a CUDA session runs on the RTX 5070 Ti. |
| M1 | **Calibration** | PnLCalib exported to ONNX; Rust post-processing; the pitch template is drawn over the sample frames with low RMSE. `PitchNotFound` on close-ups. |
| M2 | **Drawing and rendering** | Core annotation model and commands with undo; tiny-skia renderer for every v1 type; perspective arrows with roll and lift; PNG export; golden-image tests. |
| M3 | **Players** | YOLO26-seg plus SAM 2.1 masks; player cutout layer; kit-colour team assignment with overrides. |
| M4 | **API** | Command schema; MCP stdio server; HTTP server; CLI render. An agent can rebuild the Mbappé example markup from scratch. |
| M5 | **Gallery** | Gallery file and folder layout; entries from images, projects and video frames; captions, alt text, order; house style and "apply house style"; copy drawings between entries; batch calibrate/detect; gallery export (numbered images, `article.md`/`article.html`, contact sheet); all of it in the API and CLI. An agent can build a five-screenshot article gallery from a folder of frames and export it. |
| M6 | **GUI** | Full Rune editor on top of M1–M5: tools, inspector, video scrub, player picker, gallery view and filmstrip. |
| M7 | **Match data and labels** | TheAnalyst loader (lineups, kits, related files), roster paste parser, label templates, Google Fonts. Gallery-level match link and teams. |
| M8 | **Web export** | Layered HTML/SVG bundle; Google Fonts; single-file option; per-entry bundles in gallery export. |
| v2 | **Video and events** | Tracking, follow-player drawings, runs, Opta shot/pass drawing, video export. |

M1, M2 and M3 can be built in parallel once M0 is done.

### M0 results (2026-12-13)

- **Workspace:** the skeleton builds (`crates/*`, `apps/cli`). The proofs of concept are standalone workspaces under `poc/`.
- **Samples:** `scripts/cut-samples.ps1` produced 10 wide-shot frames and 3 clips (Man City v Chelsea, Ipswich v Newcastle, Fulham v Brentford). One frame shows the BBC's own on-screen analysis graphics, kept as a style reference only.
- **ort gate: passed.** Synthetic 540×960 heatmap network on the RTX 5070 Ti:
  - DirectML: about 7–10 ms
  - CUDA: about 8–10 ms (CUDA 13 and cuDNN 9 wheels in `.cuda/`, installed via uv)
  - CPU: about 55 ms

  The GPU timings include copying the 30 MB output back to the CPU.
- **Rune gate: passed** (debug build):
  - 1080p frames streamed at 50 fps through `Pixels::set_shared` used about 18% of one core and about 167 MB of memory.
  - The dashed Bézier arrow and the ellipse overlay can be dragged.
  - The HTTP call goes through `AppHandle::update`.
  - The headless `--snap` test and `cargo test` pass.
  - Windows debug builds need an 8 MiB main-thread stack.
- Setup steps are in `docs/dev-setup.md`.

### M1 progress (2026-12-13)

- **Export:**
  - `tools/export` is a uv project, using the PyTorch CPU build.
  - `export_pnlcalib.py` writes `models/pnlcalib/pnlcalib_{kp,lines}.onnx`, about 252 MB each.
  - Each model takes `image` [1,3,540,960] as RGB in 0..1 and outputs `heatmaps`, with the softmax built in.
  - The ONNX outputs match PyTorch to within 7e-6.
  - `reference_pnlcalib.py` runs the original pipeline and writes `samples/reference/pnlcalib/`.
- **Rust code:**
  - `core`:
    - `pitch`: template, PnLCalib numbering, canonical frame.
    - `homography`: normalized DLT and RANSAC.
    - `camera`: pinhole camera, projection, initialization from a homography.
    - `lm`: Levenberg–Marquardt solver.
  - `vision`:
    - `runtime`: provider order CUDA, then DirectML, then CPU; it finds `.cuda/` by itself.
    - `pnlcalib`: preprocessing, peak decoding, keypoint completion.
    - `calibrate`: the camera solver.
  - `render::debug`: overlays.
  - `football-notes calibrate <images> --out-dir <dir>`.
- **Python vs Rust:** on all 11 test frames, Rust finds the same keypoint IDs as the Python reference. Positions are within one heatmap cell (4–6 px at 1080p); the resize filters differ slightly.
- **Calibration results:**
  - **Calibrated, overlay checked by eye:** 7 frames, with keypoint RMS 3.8–7.9 px at 1080p.
  - **`PitchNotFound`:** the close-up; a steep high camera with no keypoints; the BBC analysis frame, whose solution is implausible; and ips-new-2800, which is off by 21 px. PnLCalib returns a wrong camera for the last two.
- **Solver changes from PnLCalib:**
  - The camera is initialized from a homography, with a sweep over focal lengths when the closed form fails.
  - The sign of the homography is chosen so the camera ends up above the grass.
  - Levenberg–Marquardt runs on focal length, rotation and position, then again with line residuals at weight 0.7. The line result is kept only if the point error stays reasonable.
  - Plausibility checks: focal length, camera height, camera outside the pitch, and an error cap.
- **Speed (RTX 5070 Ti, CUDA):** about 115 ms per frame for both networks plus decoding. The solve takes about 10 ms. The first frame pays about 1 s for warm-up.
- **Roboflow pitch model: tried and dropped.**
  - On every sample its overlays were worse than PnLCalib's.
  - On the three frames PnLCalib rejects it gave confident but wrong cameras, for example reading the penalty arc as the centre circle.
  - It is not supported, and all its code was removed. Frames PnLCalib cannot calibrate return `PitchNotFound`.
- **M1 is done.**

### M2 results (2026-12-13)

- **Core model** (`crates/core`):
  - `style`: colours as `#RRGGBB[AA]`, outline, font, shadow, fill. Every field has a default.
  - `annotation`: the eight v1 types, each with `space` (`pitch` in metres, `screen` in pixels), `layer` and `hidden`. Pitch points use the canonical frame: centre spot at the origin, metres.
  - `document`: the `*.fnotes.json` project (media, pitch size, calibration, annotations, theme), with load/save and a format version.
  - `command`: one tagged JSON command enum (add, update by JSON merge patch, replace, delete, reorder, clear, set calibration/media/pitch/theme, list, get, undo, redo). `Session` validates each command, rolls back on error, and keeps up to 200 undo snapshots. This enum becomes the API surface in M4.
  - `curve`: Bézier and polyline paths resampled by arc length, slices, dashes, waves.
- **Renderer** (`crates/render`):
  - `flatten`: projects each drawing through the camera into flat 2D primitives (fills, strokes, text, dim). The same primitives will feed the SVG export in M8.
  - Arrows: a ribbon of real width in metres; optional taper and tail fade; dashes and waves sized from the shaft width in pitch space; lift as a 4t(1−t) height bump, with the shadow left on the grass.
  - Roll turns the whole arrow, shaft and head together, about its centreline: 0° lies on the grass, 90° stands upright like a banner. An upright head on a flat shaft looked like a sail, so the roll was moved from the head to the arrow.
  - A head pointing away from the camera is foreshortened into a sliver. It is made longer on the grass, up to 2.5×, until it looks at least 0.8 times as long as it is wide.
  - `occlusion`: without a player mask, a grass key makes one. The grass colour is learned from the pitch area, and anything else on the pitch (players, ball, goal frame, boards, graphics) hides `under_players` drawings. White markings near the projected pitch lines count as grass, so drawings are not cut by the lines. It fails on kits the colour of the grass; the M3 masks will replace or refine it.
  - `raster`: tiny-skia painting with blurred shadows and glows, the layer stack (frame, under players, player cutout from an optional mask, over players, top), and per-drawing opacity.
  - `text`: system fonts through fontdb and rustybuzz, drawn as outlines. The same outlines are projected for text painted on the grass.
  - About 100 ms to render a 1080p frame, PNG read and write included.
- **CLI:**
  - `calibrate … --project-dir <dir>` writes a project per calibrated frame.
  - `apply <project> <commands.json>` runs a command or a list of them.
  - `render <project> -o out.png` writes the PNG. Occlusion comes from the grass key by default; `--mask players.png` overrides it, `--no-occlusion` turns it off, and `--save-mask` writes out the mask that was used.
  - `locate <project> x,y …` turns image pixels into pitch metres.
- **Tests:** 19 core tests, 6 unit tests (geometry and grass key), and 7 golden-image tests on synthetic scenes (`crates/render/tests/golden/`): arrows, shapes, spotlight, under-players with a mask, automatic occlusion, labels, and uncalibrated input. The label test runs only where Segoe UI is installed. `UPDATE_GOLDEN=1` regenerates the images.
- **Checked by eye:** demo markups on three calibrated sample frames (mci-che-0520, ful-bre-3420, ips-new-2355) follow the pitch perspective.
- **Not in M2:** model-based player masks (M3), Google Fonts (M7), SVG and HTML export (M8). The `anchor` property comes with player detection.
- **M2 is done.**

### M3 results (2026-12-13)

- **Models** (sources, sizes and hashes in `models.toml`):
  - YOLO26l-seg (Ultralytics, AGPL-3.0), exported by `tools/export/export_yolo.py` at 1280×736, a letterboxed 16:9 frame. With `nms=False` the export keeps YOLO26's NMS-free one-to-one head; the output is the top 1000 rows `[x1, y1, x2, y2, score, class, 32 mask coefficients]`. The Rust boxes match Ultralytics' own predictions.
  - SAM 2.1 tiny (Meta, Apache-2.0), exported by `tools/export/export_sam2.py` as an encoder and a batched box-prompt decoder. The ONNX masks match PyTorch at IoU 0.994–0.997.
- **Detection** (`vision::players`):
  - Keeps people (score ≥ 0.25) and the single best ball. People whose feet are more than 4 m outside the pitch lines are dropped.
  - Occasional duplicate boxes from the NMS-free head are merged.
  - Each box prompts SAM on one of two 1080×1080 tiles, so distant players keep their detail. The largest blob is kept. YOLO's mask is the fallback when SAM is unsure or missing.
  - The foot point is the bottom of the mask, and it is projected onto the pitch.
  - About 140 ms per 1080p frame on the RTX 5070 Ti for both models. The first frame pays about 1 s for warm-up.
- **Occlusion** (`render::occlusion`):
  - `Occlusion::Auto` uses the player masks together with the grass key.
  - At the rim of a mask only non-grass pixels count, so a loose mask leaves no halo. Inside, the mask counts whole, so a keeper in a grass-green kit is still in front.
  - The project setting `occlusion` can be `auto`, `players`, `grass_key` or `none`.
- **Teams** (`vision::teams`):
  - The shirt colour is the median Lab colour of the mask's torso band (rows 15–55%), leaving out grass and near-black pixels. When the torso holds two very different colours (an overlapping player), the larger cluster wins.
  - **Without kit data:** shirts are grouped bottom-up by CIEDE2000, average linkage, merged until groups differ by more than 16 ΔE. The two largest groups become teams `a` and `b`, with measured kit colours. Everyone else is `Other`: keepers, referees, assistants, staff.
  - The sample measurements back this up: teammates sit 2–14 ΔE apart, referees about 20 from the nearest team, keepers 25 or more.
  - **With kit data** (`set_teams`; filled from TheAnalyst in M7): nearest kit colour, refitted to the frame over three rounds. Goalkeeper kits are matched separately. Anyone further than 20 ΔE from every kit is `Other`.
  - `assign_player` fixes a team or role by hand and locks it. A locked detection survives a new `detect` run when it overlaps a new box (IoU > 0.5), and it decides which group gets its team id.
  - `margin` records how clearly a shirt matched.
- **Core:**
  - `players` adds `Detection`, run-length `Mask`, `Team`, `Role` and `Occlusion`.
  - `colorspace` adds HSV, Lab, CIEDE2000 (checked against the Sharma et al. reference pairs) and the learned grass colour.
  - New commands: `set_detections`, `set_teams`, `assign_player`, `delete_detection`, `clear_detections`, `set_occlusion`, `list_detections`.
- **CLI:** `detect <projects> [--no-sam] [--overlay-dir dir]` writes detections and teams into each project and prints a summary. `render` uses the project's occlusion setting.
- **Checked by eye on 8 calibrated frames:**
  - Teams are right on all of them.
  - Keepers and referees come out as `Other`.
  - Masks are tight.
  - In the demo, the dashed run goes behind Chelsea's #34, and the green-shirted keeper stands in front of the shaded box.
  - Remaining mistakes: players overlapping in a defensive wall can get mixed masks and land in `Other`. Fix those with `assign_player`.
- **Tests:** 24 core, 10 vision, 6 render unit tests, and 8 golden images. The new golden is `player_masks`: a green-kit keeper, and a loose mask with no halo.
- **Not done:** a tiled second pass for small balls. Goalkeepers are only named `Goalkeeper` when kit data has goalkeeper colours (M7); until then they are `Other`.
- **M3 is done.**

### M4 results (2026-12-13)

- **One command surface.**
  - New crate `crates/api` holds the open project, the models (loaded on first use), fonts and the frame behind a single `App::call(name, args)`. MCP, HTTP and the CLI's `apply`/`detect` all go through it; the GUI will too.
  - The 22 document commands (`core::Command`) are joined by 9 app commands: `new_project`, `open_project`, `save_project`, `project_info`, `calibrate`, `detect_players`, `render`, `pixel_to_pitch`, `pitch_to_pixel`.
- **Schema.**
  - Every core type derives `schemars::JsonSchema`. `catalog` splits the command enums into one tool per variant, each with its description and only the `$defs` it uses.
  - A unit test lists all 31 commands, so a new command can't go missing from the API.
- **MCP** (`football-notes mcp`, rmcp 3.13, stdio):
  - Server instructions explain the workflow, the coordinates and example drawings.
  - Tools carry read-only hints.
  - Changes return a JPEG preview as image content. `detect_players` previews write each player's id above them, so an agent can tell who is who.
  - A mistake comes back as a readable tool error, and the project is unchanged.
- **HTTP** (`football-notes serve`, axum, localhost only):
  - `/api` (list, call one, all-or-nothing batch, `render.png`, `preview.jpg`) and MCP over streamable HTTP at `/mcp`, on the same project.
  - Requests for other host names or from foreign web origins get 403.
- **Undo and saving:**
  - `detect_players` and `calibrate` are single undo steps (`set_detections` can now carry the teams).
  - Changes stay in memory until `save_project`. Opening another project with unsaved changes is refused unless `discard_changes` is set.
- **Done criterion:** a scripted MCP client rebuilt the "(10) K. Mbappé" markup from a bare frame: `new_project` → `detect_players` → ring, label, run, lofted pass → `render` → `save_project`. The integration test `apps/cli/tests/mcp.rs` does the same against the real binary on a synthetic frame.
- **Labels:** the default label is now the broadcast style of the reference image: plain text on a thin underline in the drawing colour, with a leader from the edge of the player's ring (`gap`, default 1.1 m). The old filled box is `"frame": "box"`. The default offset puts the label below and to the side of the player.
- **Arrow width:** documented in the schema and the agent instructions: `style.width` (about 0.15 m narrow, 0.35 normal, 0.6 wide), with the head scaling along; `head.length`/`head.width` resize the head; `head.length: 0` removes it.
- **Team fixes found along the way:**
  - Shirts are sampled from the chest (the middle half of each torso row), not the arms.
  - Grass-hued pixels much brighter than the grass count as shirt, not grass. Lime referee kits were being keyed out, which put referees into a team.
- **Tests:** 24 core, 10 vision, 6 render unit, 8 golden, 2 API unit, 2 HTTP integration, 1 MCP end-to-end. Clippy is clean.
- **Not done:** provider coordinate systems (Opta, StatsBomb, …) need verified marking tables and come with match data in M7.
- **M4 is done.**

### M5 results (2026-12-13)

- **Gallery file** (`core::gallery`): `Gallery` (title, ordered entries with id, project, slug, caption and alt text, house style, export settings) and `GallerySession` with its own undo history for gallery edits; a failed edit leaves the gallery untouched. Each entry is an ordinary project file.
- **Folder layout:** `new_gallery {path}` makes `<folder>/<folder>.fnotes-gallery.json`; new entries get `frames/<slug>.fnotes.json`. Paths inside the folder are stored relative; images outside it stay referenced by absolute path and are never copied.
- **Entries:** `add_entry` from an image, an existing project, or a video and a time. Video frames are grabbed at full resolution with the `ffmpeg` CLI into `frames/` (`media::grab_frame`), and the project records the source video and time. By default the new entry is calibrated and opened; `detect_players: true` also finds the players.
- **Switching:** `open_entry` makes an entry the current project, so every single-frame command (drawings, `detect_players`, `render`, undo) acts on it. Entries keep their unsaved changes and undo history in memory while another one is open; `save_gallery` writes the gallery file and every changed entry. Closing a gallery with unsaved entries needs `discard_changes`.
- **House style:** per drawing type, plus `all`. A new drawing in an entry starts from it, and the caller's own style fields win. `apply_house_style` restyles existing drawings (optionally only some entries or types) through the new `update_annotations` command, one undo step per entry. House teams give `detect_players` kit colours for entries without their own.
- **Copying:** `copy_annotations` repeats drawings on other entries. Pitch drawings keep their pitch coordinates; screen drawings are scaled to the target frame's width.
- **Batch:** `process_entries` calibrates and/or detects players in many entries, skipping finished ones unless `redo`, and reports each entry's result or error instead of stopping.
- **Export:** `export_gallery` (and `football-notes export-gallery <gallery>`) writes `01-<slug>.png|jpg|webp`, … in gallery order with an optional maximum width, plus `article.md`, `article.html` (one `<figure>` per entry with alt text, caption, width and height) and `contact-sheet.png`. Files whose bytes haven't changed are not rewritten. Exporting only some entries writes their images but not the article or contact sheet, which cover the whole gallery.
- **API:** 17 gallery commands plus `update_annotations`, 49 commands in all, through MCP, HTTP and the CLI. `gallery_info` lists each entry's number, caption, calibration, people, drawings and unsaved state. The agent instructions describe the gallery workflow.
- **Done criterion:** a scripted MCP client built a five-screenshot gallery with the real models: four frames and one frame grabbed from a clip, each calibrated (4.4–7.9 px) with players detected; a ring, a broadcast label and a run on each, all styled by the house style; then a reorder, a new caption, a thinner house arrow applied to every entry, `save_gallery` and `export_gallery`. A second export through the CLI rewrote nothing.
- **Tests:** 27 core, 1 media, 5 API unit, 2 gallery integration (an article gallery from synthetic projects; entries grabbed from a generated video, skipped when ffmpeg is missing), plus the earlier suites. Clippy is clean.
- **Not done:** "Collect files" (copying outside images into the gallery folder), the gallery-level match link (M7), per-entry web bundles (M8), and the GUI gallery view and filmstrip (M6).
- **M5 is done.**

### M8 results (2026-12-13)

- **SVG writer (`render::svg`):** the same flattened primitives the PNG uses, written as SVG with `viewBox` = the frame in pixels. Fills and strokes become paths (round caps and joins), fades become user-space linear gradients, blur and shadows `feGaussianBlur` with the raster blur's sigma, dimming an even-odd path over the frame, translucent drawings a group `opacity`. Labels are real `<text>` in their family at the raster's position (baseline at cap height), with `textLength` set to the measured advance so the width matches the PNG whatever the browser's shaping; `text: outlines` writes glyph paths instead (exact letters, the text kept as a `<title>`). A drawing whose text has no font is left out, as in the PNG.
- **Bundle (`api::web`, `export_web`):** `<project>-web/` with `index.html`, `frame.jpg` (or webp/png, optional `max_width`), `under.svg`, `cutout.webp` and `over.svg` (over-players and top). The cutout is the frame's pixels where players stand **and** an under-players drawing paints, transparent elsewhere and cropped to that box, placed by CSS percentages: 55 KB on the sample against 1.6 MB for all players. The SVGs are inlined in the page (an `<img>` SVG can't load web fonts); the standalone files `@import` their fonts. Google families come from a `fonts.googleapis.com/css2` link asking for the weights used (the nearest the family has, or its axis range for a variable font); installed fonts are named and fall back to Segoe UI/Arial. A gallery entry brings its alt text and caption into a `<figure>`. Unchanged files aren't rewritten.
- **Single file:** `export_web {path: "x.html"}` (or `single_file`) puts the images in as data URLs and embeds the cached Google font files as `@font-face` (only that family's files: the OFL allows embedding). Checked in a browser: no outside requests, the font loads, 0.8 MB for the 1080p sample.
- **Gallery:** `export_gallery {web: true}` (setting `export.web`) writes `web/<nn-slug>/` per entry and `article-web.html` with every figure; ids inside each figure's SVGs are prefixed so several figures share a page.
- **Entry points:** API command `export_web` (60 commands); CLI `export-web <project> [-o dir|file.html] [--outlines] [--format] [--max-width] [--title]` and `export-gallery --web`; GUI Export… offers "Web page" (a single `.html`) next to PNG, and the gallery view has "+ web pages".
- **Checked in the browser** on the Fulham v Brentford frame with a ring under a player, an arrow, a distance tag and a Barlow Condensed label: at 1:1 the page matches the PNG (ring behind the player's boots, label at the same place and width).
- **Tests:** SVG writer 2, URLs for Google Fonts 1, cutout crop and standalone SVG 2, end to end 3 (bundle and single file, gallery pages with unique ids, the sample frame written to `target/tmp/web-sample/` for a look). All workspace tests pass; clippy is clean.
- **Not done:** fonts that are installed but not Google Fonts are not embedded (licences vary), so readers without them see the fallback; the spotlight (dim) and blurred shadows were not compared with the PNG in a browser yet; no option in the GUI for the folder form or outlines (the CLI and API have them).
- **M8 is done.**

### M7 results (2026-12-13)

- **Model (`core::fixture`):** `Match` (source, match id, file, description, date, home and away `MatchTeam`s with provider id, name, code, kit, formation, and `RosterPlayer`s with id, number, names, position, side, starter, captain, minutes on/off). A frame's document stores it under `match`, with its own `label_template`; detections and labels carry a `roster_id`. Document commands `set_match` and `set_label_template`; `assign_player` takes `roster_id` (sets the side's team and goalkeeper role, and frees the player from any other detection). Changing the template or the line-up rewrites every label that names a player.
- **TheAnalyst loader (`data::theanalyst`):** any `theanalyst_<matchId>_<kind>.json` finds its siblings; `_match.json` gives teams, line-ups (starters, substitutes, captain, formation) and substitution minutes, `_matchstats.json` the kit colours. Tested on Fulham v Brentford: on the sample frame the measured white and dark groups become Fulham (home) and Brentford (away) from the kit colours alone; fixes by hand stay.
- **Roster paste parser (`data::roster`):** numbered lists (`10 Mbappé`, `1. Raya`, `#7 Saka`, `Mbappé (10)`), CSV/TSV with or without a header, broadcaster style (`Arsenal (4-3-3): Raya; White, Saliba (Kiwior 71) … Subs: …` with captain, goalkeeper and came-on marks), several teams in one paste, "first eleven started" when there is no Subs line, and notes for rows to check (no number, duplicate number). Ids are stable across re-pastes (`home-cesar-palacios`).
- **API (59 commands):** `load_match`, `match_info`, `unlink_match`, `parse_roster`, `set_roster`, `label_player`, `install_font`, `list_fonts`, plus the two document commands. Linking a match is one undo step: teams with kits from the match (or the frame's measured split renamed home/away when the match has no colours), players sorted into them again. Scope `gallery` sets the house match and teams, updates every entry without a match of its own, and new entries get a copy; `set_house_style {label_template}` is the gallery's template. `Session::dispatch_all` makes compound changes one undo step.
- **Fonts:** a family named in any style is fetched on first draw (§6.5); `render` reports `fonts_missing` when one can't be had and a fallback is used. The CLI renders the same way. Variable fonts get the requested weight (`wght` axis).
- **GUI:** a Match section (load a TheAnalyst file, paste a line-up into a dialog that reads it live and shows notes, "for the whole gallery", label template, unlink); a "Who is this" list in the player inspector (that team's players by number, search, subs and minutes marked, who is already assigned); the label tool and Name… label a known player at once, and the name dialog offers the line-up; the label font is any family name, with quick picks. Enter in text fields now uses `on_submit` (it was wired to the field's clear button before).
- **Tests:** data 8, core 29, API catalog/fonts 6 (+1 network), match flows 4 (+1 network: a Google Font by name, downloaded and reused), GUI 12 (line-up paste, picker, labels, template). Clippy is clean.
- **Not done:** an editable cleanup table (fix rows in the pasted text instead); kit colours for goalkeepers; picking the right kit when the TheAnalyst file has a team's third kit; Opta events (v2).
- **M7 is done.**

### M6 results (2026-12-13)

- **App:** `apps/gui` (`football-notes-gui`), Rune at the pinned rev, dark theme (its own sRGB palette, window forced to the dark scheme). Every button and gesture is an `App::call` on the shared `App`, run in order on a worker thread; results come back to the UI through the Rune waker. Edits from HTTP/MCP clients (`--api PORT`) bump the App's revision and the window refreshes.
- **Editor:** tools column, viewport (fit, wheel/pinch zoom, pan), inspector. Drawings are built from pointer gestures in pitch metres when the camera is known (snapped to players' feet), previewed live through the real renderer's geometry, and edited by handles or moved whole on the grass; changes go out as merge patches (one undo step each). Hit-testing (`render::hit`) works on the flattened drawing geometry, topmost first. Inspector: colour, width, opacity, shadow, zone fill, arrow line/lift/head/bend, ring radius, label text/frame/size/font/colour, layer and order, delete, "use as house style". Players: click to select, team buttons (kept as manual fixes), quick ring or name label with the names already used.
- **Gallery view and filmstrip:** thumbnail grid in article order with badges (no camera, no players, no drawings, unsaved, missing file), caption and alt text, earlier/later, open, remove, add images or frames from a video, process all, apply house style, export. The filmstrip and Page Up/Down move between pictures while editing.
- **Video:** the frame picker described in §10. Speed work, measured on the 65-minute 1080p50 recording on a network share: a single frame through the ffmpeg CLI costs about 200 ms whatever the seek mode, almost all of it starting ffmpeg and opening the file; decoding more frames after that is ~0.4 ms each (3.5 ms with RGBA output). So `media::FrameReader` keeps one ffmpeg open per video and reads raw frames forward; the GUI's video thread (`scrub.rs`) keeps a 640 MB frame cache, backfills a second when stepping back past it, and decodes only the newest request. Result: step forward 3.5 ms, step back over seen frames instant, a jump 270–340 ms. CUDA/D3D11 decoding was slower for single frames, and keyframe-only seeking no faster. Taken frames are stored at their frame time rounded down to the millisecond, so the saved picture is exactly the frame on screen (tested).
- **Keyboard:** tool letters, Ctrl+Z/Y/S/O/E/G/0, Delete, Escape, Enter, Page Up/Down; in the video view arrows, Home/End, Enter, F. Text fields keep their own keys (the app's handler only sees keys no focused field took; tested).
- **Tests:** 11 headless GUI tests through the real view (draw, select, move, delete/undo, restyle, label, team change; gallery caption/order/open/filmstrip/save; API edits reaching the window; typing in a field; video scrubbing; the decoder's reuse, cache, backfill and frame identity; taking moments into a gallery), plus 2 ignored ones for a long recording (`FOOTBALL_NOTES_LONG_VIDEO`). Screenshots go to `target/tmp/gui-*.png`. Clippy is clean.
- **Not done:** drag-to-reorder and multi-select in the gallery (buttons instead); the "unsure team" and "drawings skipped" badges; occlusion during live drag previews (the preview is drawn over the players until it is placed); arrow roll and the drawing space in the inspector; instant drag previews over the whole video (a background keyframe "storyboard", about 40 s to build for a 65-minute file, would give them).
- **M6 is done.**

---

## 12. Licensing and credits

- **Project:** AGPL-3.0-or-later.
- **PnLCalib:** weights CC BY 4.0 (credit: Gutiérrez-Pérez & Agudo, arXiv:2404.08401). Code GPL-2.0-or-later, which is AGPL-compatible. The post-processing is reimplemented in Rust, not copied.
- **Ultralytics YOLO26:** AGPL-3.0.
- **SAM 2.1:** Apache-2.0. **MobileSAM:** Apache-2.0.
- **Fonts:** Google Fonts (OFL/Apache), loaded and cached at runtime.
- **Not used:** RF-DETR PML-licensed sizes, SAM 3 (custom licence), BroadTrack (non-commercial), the Sportlight 2023 code (no licence), SoccerMaster (code has no licence yet; on the watch list).
- **Test footage:** broadcast clips are never committed. For CI, look for openly licensed footage.

---

## 13. Risks and open items

| Risk / item | Mitigation |
|---|---|
| Rune API churn (thousands of commits a month, one main author) | Pin a revision, thin GUI crate, M0 proof of concept as a go/no-go gate, gpui as plan B. |
| `ort` and CUDA on Blackwell (needs CUDA 12.8+) | Check in M0; DirectML fallback. |
| PnLCalib speed (CPU post-processing) and Rust port effort | Profile in M1; port step by step, testing against the Python reference outputs. |
| Calibration on frames with few lines | Quality gate; reuse the camera position across a clip (v1.1). |
| Distant players and ball detection with stock YOLO | Tiled ball pass; manual ball placement; fine-tune in v2. |
| Opta goal-mouth constants and provider marking definitions | Verify against the documentation before v2. |
