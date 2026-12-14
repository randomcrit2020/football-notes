# Developer setup (Windows)

## Toolchain

- Rust stable (MSVC), `cargo`
- `uv` (Python only for model export scripts and the NVIDIA runtime wheels)
- `ffmpeg` on PATH (video probing, frame grabs, sample cutting)

## GPU inference (ONNX Runtime via `ort`)

`ort` 2.0.0-rc.15 downloads an ONNX Runtime build with CUDA 13 and DirectML providers.

- **DirectML** works with no extra installs on any DX12 GPU (Windows only).
- **CUDA** needs the CUDA 13 runtime and cuDNN 9. Install NVIDIA's wheels into a git-ignored
  project folder, with no admin rights and no system install:

```powershell
uv pip install --target .cuda nvidia-cuda-runtime nvidia-cublas nvidia-cufft nvidia-cudnn-cu13
```

The DLLs land in `.cuda\nvidia\cu13\bin\x86_64` and `.cuda\nvidia\cudnn\bin`. Until the app adds
them to its DLL search path itself, put them on PATH for the session:

```powershell
$env:PATH = "$((Resolve-Path .cuda\nvidia\cu13\bin\x86_64).Path);$((Resolve-Path .cuda\nvidia\cudnn\bin).Path);$env:PATH"
```

Check:

```powershell
uv run --no-project --with onnx --with numpy poc/ort-cuda/make_model.py poc/ort-cuda/synthetic.onnx
cargo run --release --manifest-path poc/ort-cuda/Cargo.toml -- poc/ort-cuda/synthetic.onnx cpu directml cuda
```

## Rune

The GUI (`apps/gui`) pins Rune to one `dev` revision and repeats Rune's `[patch.crates-io]`
entries at the same rev in the root `Cargo.toml`. The first build compiles all of Rune and takes
about five minutes. On Windows the main thread needs an 8 MiB stack (`.cargo/config.toml`). The
original proof of concept is still in `poc/rune-viewport`:

```powershell
cargo run --manifest-path poc/rune-viewport/Cargo.toml -- samples/frames/motd1212-mci-che-0520.png
cargo run --manifest-path poc/rune-viewport/Cargo.toml -- --snap snap.png
curl.exe http://127.0.0.1:7878/arrow/300/420/520/180/760/300
```

## Test footage

Broadcast footage is copyrighted and git-ignored. Cut local samples from a recording with:

```powershell
./scripts/cut-samples.ps1
```

## The models: downloaded or made

The app's zip has no models. `crates/api/src/fetch.rs` lists the five ONNX files with their
size and SHA-256 and downloads them from the GitHub release named in `fetch::RELEASE`
(`models-1`): the GUI offers it on first open (and again from Find the camera, Find players
or Make clip while any is missing), the CLI with `football-notes models --download`. Each file
is written as `.part` and takes its name only when its size and hash match; a stopped download
keeps the finished files. The models are looked for in `models/` here, next to the program or
above it, then in `%LOCALAPPDATA%\football-notes\models`; a download goes next to the program,
or to that app-data folder when the program's folder can't be written.

A downloaded folder holds `release.txt`; there a file of the wrong size counts as missing. In a
folder without it (models made by hand, below) only an absent file does, since the exported
bytes vary with the PyTorch version.

**New models:** export them, upload the five files to a new release (`models-2`, not marked
latest), and change `RELEASE` and `FILES` (sizes from `Get-Item`, hashes from `Get-FileHash`).
Folders with an older `release.txt` then fetch the files whose size changed; a new file that
happens to keep the old size needs a new name.

## Pitch calibration models (PnLCalib)

The ONNX files are git-ignored. Build them once (downloads the CC BY 4.0 weights into
`tools/export/.cache/`, about 500 MB, and needs a PnLCalib checkout at
`tools/export/.cache/PnLCalib`):

```powershell
git clone https://github.com/mguti97/PnLCalib tools/export/.cache/PnLCalib
uv run --project tools/export tools/export/export_pnlcalib.py
```

Then calibrate frames and write overlays:

```powershell
cargo run --release -p football-notes-cli -- calibrate samples/frames --out-dir samples/out/calibrate
```

`--device cpu|cuda|directml` forces a provider. `tools/export/reference_pnlcalib.py` regenerates
the Python reference outputs in `samples/reference/pnlcalib/`.

## Player models (YOLO26-seg and SAM 2.1)

The checkpoints come from Ultralytics and Meta; `models.toml` lists the URLs, sizes and sha256.
Download them into `tools/export/.cache/weights/`, clone SAM 2 next to them, and export:

```powershell
Invoke-WebRequest https://github.com/ultralytics/assets/releases/download/v8.4.0/yolo26l-seg.pt -OutFile tools/export/.cache/weights/yolo26l-seg.pt
Invoke-WebRequest https://dl.fbaipublicfiles.com/segment_anything_2/092824/sam2.1_hiera_tiny.pt -OutFile tools/export/.cache/weights/sam2.1_hiera_tiny.pt
git clone --depth 1 https://github.com/facebookresearch/sam2 tools/export/.cache/sam2
uv run --project tools/export tools/export/export_yolo.py
uv run --project tools/export tools/export/export_sam2.py
```

This writes `models/yolo26/yolo26l-seg.onnx` and `models/sam2/sam2_{encoder,decoder}.onnx`.
`export_sam2.py` also compares its ONNX masks with PyTorch on a sample frame.
`tools/export/reference_yolo.py samples/frames` writes Ultralytics' own detections to
`samples/reference/yolo26/` for comparison.

Then find the players in calibrated projects:

```powershell
target/release/football-notes.exe detect samples/projects --overlay-dir samples/out/players
```

The overlays tint each mask with its team colour (magenta: other, red box: unsure). Fix a
player by hand with a command such as
`{"command": "assign_player", "id": "p12", "team": "b", "role": "goalkeeper"}` through `apply`.

## Drawing and rendering

Create a project for each calibrated frame, add drawings with commands, and render:

```powershell
cargo build --release -p football-notes-cli
target/release/football-notes.exe calibrate samples/frames --project-dir samples/projects
target/release/football-notes.exe locate samples/projects/motd1212-mci-che-0520.fnotes.json 825,748
target/release/football-notes.exe apply samples/projects/motd1212-mci-che-0520.fnotes.json my-commands.json -o samples/projects/demo.fnotes.json
target/release/football-notes.exe render samples/projects/demo.fnotes.json -o samples/out/demo.png
```

A commands file holds one command or a list, for example
`[{"command": "add_annotation", "annotation": {"type": "ellipse", "center": [-29.0, -13.4]}}]`.
Any API command works there (`detect_players`, `render` with a `path`, …); if one fails,
nothing is saved. `locate` turns image pixels into pitch metres, to place drawings by hand
until the GUI exists.

`under_players` drawings go beneath anything on the pitch that isn't grass, using a mask made by
keying out the grass colour. `--save-mask mask.png` writes that mask so you can check it,
`--mask` uses your own (white = in front), and `--no-occlusion` turns it off.

Golden images live in `crates/render/tests/golden/`. After an intended visual change, look at the
new images and regenerate them:

```powershell
$env:UPDATE_GOLDEN = 1; cargo test -p football-notes-render --test golden; Remove-Item Env:UPDATE_GOLDEN
```

## API (MCP and HTTP)

Every command is in `football-notes schema` (names, descriptions, JSON argument schemas). The
same list is served to agents.

**MCP over stdio**, for Claude Code or any MCP client. The server finds `models/` next to the
program, so it can be started from any folder:

```powershell
claude mcp add football-notes -- C:\calcs\football-data\target\release\football-notes.exe mcp
```

Options: `--project file.fnotes.json` opens a project first, and `--preview-width 0` turns off
the JPEG preview that follows each change (default 1280 px wide).

**HTTP** on localhost, with MCP over streamable HTTP at `/mcp` on the same project:

```powershell
target/release/football-notes.exe serve --port 7878 --project samples/projects/demo-0520.fnotes.json
```

- `GET /api` lists the commands.
- `POST /api/<command>` takes the argument object as the JSON body; an empty body is fine.
- `POST /api` takes one `{"command": ...}` object or an array of them, all or nothing.
- `GET /api/render.png` returns the full render; `GET /api/preview.jpg?max_width=800&show_ids=true` a preview.
- Add `?preview=true` to a POST to get the preview back as base64.

Errors come back as `{"error": ...}`:

| Status | Meaning |
|---|---|
| 400 | Bad arguments |
| 404 | Unknown command or id |
| 409 | Conflict (duplicate id, unsaved changes) |
| 422 | Invalid drawing, or pitch not found |
| 500 | A model or file failed |

The server only answers local clients: other host names and requests from web pages (a
foreign `Origin`) get 403.

Example:

```powershell
Invoke-RestMethod -Method Post http://127.0.0.1:7878/api/add_annotation -ContentType application/json -Body '{"annotation": {"type": "ellipse", "center": [-30, -10]}}'
```

Changes stay in memory until `save_project`.

## Galleries

A gallery is a folder holding all the screenshots of one article: `<folder>.fnotes-gallery.json`, one project per entry in `frames/`, and the exports. Build it through MCP or HTTP (`new_gallery`, `add_entry`, `open_entry`, drawing commands, `save_gallery`, `export_gallery`), then re-export from the command line whenever the drawings change:

```powershell
.\target\release\football-notes.exe export-gallery samples\out\gallery-demo --format jpeg --max-width 1600
```

The export folder (default `export/` inside the gallery) gets `01-<slug>.jpg`, … in gallery order, `article.md` and `article.html` with each picture's alt text and caption, and `contact-sheet.png` for a quick review. Unchanged files are left alone. `add_entry` with `video` and `time` needs `ffmpeg` on PATH.

## Web export

A picture can go to the web as layers instead of one flat image, so the labels stay text (searchable, crisp at any zoom, in the same Google Font) and the drawings scale with the page:

```powershell
.\target\release\football-notes.exe export-web samples\projects\motd1212-ful-bre-3720.fnotes.json -o out\web
.\target\release\football-notes.exe export-web samples\projects\motd1212-ful-bre-3720.fnotes.json -o out\picture.html
.\target\release\football-notes.exe export-gallery path\to\article --web
```

The folder form writes `index.html`, the frame, `under.svg`, `cutout.webp` (players in front of under-player drawings) and `over.svg`; copy the `<figure>` and the `.fn-*` style rules from `index.html` into a post. A `.html` output is one file with the images and Google fonts inside. `--outlines` turns labels into shapes when the exact PNG letters matter more than live text. In the GUI, Export… → "Web page"; in the gallery view, "+ web pages".

## Match data, names and fonts

- **TheAnalyst (Opta) files:** load any `theanalyst_<matchId>_*.json` (GUI: Match → Load match file…, API: `load_match`). The other files of the match are found in the same folder; `_match.json` gives the line-ups and `_matchstats.json` the kit colours. The frame's teams become home and away and the found players are sorted into them by shirt colour.
- **Pasted line-ups:** Match → Paste line-up… reads numbered lists, `Name (10)`, spreadsheet rows and broadcaster text (`Arsenal (4-3-3): Raya; White, Saliba … Subs: …`) as you type, flags rows to check, and sets them for home or away (API: `parse_roster`, then `set_roster`).
- **Who is who:** click a player and pick their name from their team's line-up; the label tool (T) then writes their name straight away. What labels say comes from the template (Match → Labels say, default `({shirtNumber}) {matchName}`); changing it rewrites every name label. With a gallery open, "For the whole gallery" links the match and template to every picture.
- **Fonts:** type any font name in a label's Font field. An installed font is used as it is; a Google Fonts family is downloaded once into `%LOCALAPPDATA%\football-notes\fonts` (set `FOOTBALL_NOTES_FONTS` to use another folder) and loaded from there afterwards. Each family keeps its licence file next to it.

The real-data test (`cargo test -p football-notes-api --test matches`) uses the Fulham v Brentford files under `Y:\Notebooks\soccerdata\TheAnalyst_data\EPL\2026` when they are there, and skips otherwise. `cargo test -p football-notes-api -- --ignored` also downloads a Google Font.

## Desktop editor

```powershell
cargo run --release -p football-notes-gui -- samples\frames\motd1212-ful-bre-3720.png
cargo run --release -p football-notes-gui -- path\to\article            # a gallery folder
cargo run --release -p football-notes-gui -- path\to\match.mkv --api 8790
```

Open (or drop on the window) a frame, a project, a gallery or a video. `--api PORT` also serves
the HTTP API and MCP (`/mcp`) on the open project, so an agent can work in the window while you
watch; its changes show up straight away. `--models` and `--device` work as in the CLI.

- **Editor:** tools on the left (V select, R ring, E vision cone, P pass, A run, W dribble, N line, Z zone,
  K link, D distance, T label, G text on the grass, S spotlight, F freehand, C camera), inspector on the right. Drawings snap
  to a player's feet, are placed on the pitch when the camera is known, and can be dragged by
  their handles or moved whole. Click a player to change their team or give them a ring or a
  name. Ctrl+Z / Ctrl+Y (the arrows in the top bar), Delete, Ctrl+S, Ctrl+O, Ctrl+E export.
  In any drawing tool a click on a drawing selects it and its handles drag, so there is no need
  to go back to V between drawings; a drag on empty grass draws. Double-click a label to edit
  its text. A label's font is one dropdown: fonts in use, suggestions and downloaded Google
  Fonts, plus "Google Font…" (type any fonts.google.com family; Enter downloads it once) and
  "Font on this computer…".
- **Naming players:** click a player, pick their name from "Who is this": the list folds away
  and the status line says who they are (a name label they had is rewritten). Change… reopens
  the list, Done (or Esc, or empty grass) finishes, "Next unnamed player" goes on to the next.
  The players list shows each matched player's number and name; hovering a row, or a player in
  the picture, outlines them and tags them with their id (and name). While a player is selected
  or the pointer is over the list, every player shows a small id tag (dimmer once named), and a
  click on a tag picks that player; I or "IDs" in the view bar keeps the tags up.
- **Rings and labels:** a click with the Ring tool on a player makes a ring sized to them
  (hovering shows it first); drag its dots to adjust. A label placed or dragged onto a ring, or
  onto a ringed player, points at the ring's centre and its line starts at the ring's edge;
  moving or resizing the ring takes its label along (one undo step).
- **Selecting several:** in the Select tool, drag a box on empty space (drawings wholly inside
  it, or those it touches if none is), Shift-click to add or remove one, Ctrl+A for all.
  Delete, copy, duplicate and hide then work on all of them, dragging one moves them all, and
  the right panel lists them. Ctrl-drag (or Shift+wheel, or a trackpad) pans.
- **Lines and shapes:** N draws a straight line between two points (ends snap to players);
  Shift while drawing freehand makes the stroke straight. The Zone tool draws corner by corner
  by default; Rectangle, Ellipse and Circle under its button draw in one drag between opposite
  corners (on the pitch, sides along the touchline; a circle is round in metres).
- **Joining links:** drag a link's end onto another link's end and let go: they become one
  link (Ctrl+Z splits them again). Or select both and "Join into one link". API: `join_links`;
  `delete_annotations` deletes several in one undo step.
- **Copy and paste:** Ctrl+C / Ctrl+V (also into another picture of a gallery: pitch drawings
  land on the same place on the pitch), Ctrl+D duplicates, right-click empty space to paste
  there.
- **Styles that carry over:** a new drawing starts with the style of the last drawing of its
  kind that was changed (rings, arrows, lines without a head, labels and so on, each on the
  pitch or the screen, since widths are metres on one and pixels on the other); a gallery's
  house style is the start. The app keeps them in `%APPDATA%\football-notes\styles.json`
  (`apps/gui/src/styles.rs`). Copy style / Paste style (Ctrl+Shift+C / V, the inspector's
  Actions, the right-click menu) puts one drawing's colour, width, opacity, shadow, fill and
  font on all the selected drawings in one undo step; between pitch and screen drawings the
  width and text size stay as they are.
- **Vision cones (E):** drag from a player the way they look (a click points it at the right-hand
  goal); a wedge on the grass, fading towards its far edge. The dot at the far end turns and
  lengthens it, the one at the corner widens it; the inspector has rotation (typed degrees; ↺ / ↻
  turn by a typed step, 15° at first; Turn around), spread, length and fade, as numbers. A new cone takes the last cone's
  spread, length, fade and style. In a clip it stays where it is drawn (it shows where a player
  looked at that moment), so it never follows a player. API: `"type":
  "cone"` (`Cone` in `crates/core/src/annotation.rs`, painted by `cone` in
  `crates/render/src/flatten.rs`).
- **Text on the grass (G):** click the pitch and type: the text is painted flat on the grass in
  perspective (a label with `on_grass`, under the players). The inspector's "On the grass"
  switches any label between that and a screen label; on the grass it has Size (metres) and
  Rotation (typed degrees, ↺ / ↻ by the typed step, Turn around), and the dot beside the text
  turns it. Its colour is the Text colour. New grass text takes the last one's size, rotation and
  style, apart from name labels. Needs the camera (a calibrated picture).
- **Exact numbers:** every slider in the inspector has a number box beside it (Enter applies,
  ↑ / ↓ step it); typed values may go past the slider's ends.
- **"?" (bottom right, F1 or ?):** every feature and shortcut in one list.
- **Right-click:** a menu for what is under the pointer. A drawing: copy, duplicate, edit text
  (labels), hide, layer, bring forward / send backward, delete. A ring also: add or edit its
  name label, spotlight it, glow, delete with its label. A player: name (or edit the name
  label), ring, ring and name, spotlight, team or role. In the Camera tool: delete a hand-placed point, or put a moved one
  back. Empty space: the view and the select tool. During a zone or link, right-click finishes it.
- **Drawings list:** at the top of the right panel, every drawing grouped by layer (top first)
  with what it is ("Run arrow, 14 m", "Ring on (8) César Palacios"). Click one to select and
  edit it, ↑ ↓ to step through, Hide/Show per row (hidden drawings stay in the project but are
  not drawn or exported).
- **View:** the bar at the bottom left zooms out/in, fits (Ctrl+0), shows actual pixels (Ctrl+1),
  shows every player's id tag (I) and locks the view (L). Mouse wheel zooms at the pointer, a trackpad scrolls and pinches,
  Shift+wheel pans sideways, Ctrl-drag pans. The picture always stays in the window.
  Locked, dragging and the wheel leave the view alone, so drawing never moves it by accident.
- **Camera (C):** how the camera fits the pitch. Yellow lines are the pitch markings where the
  camera puts them; dots are the keypoints the pitch model found (green on the mark, orange a few
  pixels off, hollow when the automatic fit left them out, blue when moved by hand), each with a
  tick to where the camera puts it; cyan lines are the lines the model found. If a line is
  slightly off, drag a dot or a cyan line end to where it really is. A straight yellow line
  shows two square handles under the pointer: drag one to turn the line around the other (to fix
  its direction), or drag the line to move it sideways; it is then held by two magenta points
  you can move again. The camera refits after each move, as far as the other points allow, and
  every drawing follows. Click a hand-placed point (here or in the panel) to select it; Delete
  or right-click removes it. The panel lists the hand fixes with Put back / Delete, and "Back to
  the automatic fit". Nothing is thrown away: the model's points are kept in the project. API:
  `camera_info`, `adjust_camera`. Projects calibrated before this need "Find the camera again"
  to show the points (dragging yellow lines works either way).
- **Gallery:** Ctrl+G or the Editor/Gallery switch. Thumbnails in article order with what each
  still needs; caption and alt text, order, process all, house style, export. While editing a
  gallery picture the filmstrip along the bottom (or Page Up / Page Down) moves between them.
- **Video:** the frame fills the window, with a timeline for the whole video and a fine one for
  the minute around the current moment. ← → one frame, Shift ±1 s, Ctrl ±10 s, ↑ ↓ ±1 min,
  Home/End, a "Go to" box (`47:12.5`, `1:02:03`), Enter takes the frame, F hides the panels.
  With a gallery open each frame becomes a picture and the video stays open for the next one:
  click a picture in the strip below (or "Draw on this picture" in the gallery) to draw on it,
  and "Back to video" at the start of the strip returns to the video where you left it.
  Without a gallery the frame is saved next to the video and opened for drawing.
- **Clips:** "Make clip…" under the video picks the camera shot around the moment shown (from
  the hard cut before it to the one after, at most 10 s either side; Start here / End here move
  its ends) and makes it in the background: about a quarter of a second a frame on a GPU, with
  its progress and a Stop button. The clip then opens as a project with a timeline under the
  picture: Play (Space), −1 / +1 (`,` `.`, `<` `>` ten frames), Home / End, and the slider. A
  drawing on the pitch is in metres, so one on empty grass stays on that spot while the camera
  pans and zooms. A ring, label or spotlight put on a player follows them through the clip, and
  every drawing with several points (an arrow's ends, a link's points, a zone's corners, a
  distance's ends, each spotlight hole) keeps each point that is on a player on that player: a
  pass stays between passer and receiver, a zone between three players stretches with them, and
  points on empty grass stay put. Each point is one or the other, and you can see which: with
  the drawing selected, a point on a player has a round handle with a ring, a point on the pitch
  a square one. To change one, pick Player or Pitch for it under Follow in the inspector (Corner
  1, Start, End…), or right-click the point ("follow the player here" / "stay on the pitch");
  Player moves the point onto the player nearest it. Dragging a point onto a player attaches it
  as well, and dragging it away from everyone leaves it on the pitch. A ring or label has one
  "Moves with: Player / Pitch" switch. "Move as a whole with one player" keeps a drawing's shape
  and moves it with one player; "Point by point instead" goes back. A freehand stroke follows
  only as a whole. The inspector says
  whom a drawing follows, "Paint their route" adds a route trail on the grass behind them from
  the frame shown (solid or dashed, the whole route or its last 2 or 4 seconds, fading at the
  old end, an arrowhead at the player, start and stop frames), and where the tracking swapped
  two players, dragging the drawing onto the right one (or "Follow the player here from now
  on") makes it follow them from that frame on; their trail changes with it. "Export video…"
  writes `<project>.mp4` with every drawing, frame by frame.
- **Fixing the tracking:** if a player's id changes (the tracking lost them behind someone and
  started again) or two players swap ids, click the player (I shows every id). Their Tracking
  section says how long they are followed and offers the fixes: "Same player as" lists the
  tracks of their team that end just before they start, or start just after they end, nearest
  first; "Swapped with, from this frame" lists the players near them now; "Someone else from
  this frame on" splits the track where it jumped to another person. After a fix the tracks
  are rebuilt from where the people were found in each frame, so routes, rings, labels and
  every following point take the corrected way; drawings that followed a joined track follow
  the one it joined. Fixes are saved in the project and listed in the Clip section, each with
  Take back (Ctrl+Z works too). "Track the players again" (in the Clip section with nothing
  selected, and in a player's Tracking section) re-runs the tracking on a clip made with an
  older version: a second or two, then the status line at the bottom says "Tracked again" with
  how many players are followed. Drawings keep their players; fixes are cleared. Moving through the clip is not an
  unsaved change, and undo keeps the frame shown.

How a clip is made (`api::clip`): the pitch model and the players model look at every frame
(`detect`). Then `solve` (`vision::shot`) gives the whole shot one camera position, one lens
distortion value and a direction and zoom per frame: each frame is fitted from its neighbours,
frames that disagree with the frames around them are dropped and filled in, the result is
smoothed, and the camera is pulled onto the painted lines found in the picture (twice, the
second time with the lens bend known, so lines near the edges hold still). On the Arsenal v Real
Madrid test shot (730 frames, 720p) the lines sit 2.8 px (1080p) from where the camera draws
them, and frame-to-frame jitter at the picture centre drops from 8.4 px (each frame alone) to
0.03 px. Then `vision::track` follows the players on the pitch in metres: constant-velocity
prediction, a gate that grows while someone is hidden, a wider same-team second chance (feet
jump when two players overlap), and broken tracks joined afterwards when one ends near where
another starts. One player must never hold two tracks: when someone runs across a player the
detector can find them twice, so a second box of the same team within 0.6 m is left out, a
box right next to a player already followed doesn't start a new track, and two tracks of a team
that stay together, or take turns being seen, are joined (twice: before and after the broken
tracks are joined). Two people seen side by side are never joined. On the Arsenal v Real Madrid
clip at 12:41 (an Arsenal player crossing a Madrid player) this turned two alternating ids into
one, and 58 tracks into 42. On the test shot: 26 tracks, 14 through the whole shot. The result is the clip's
data file (`<video>-<from>-<to>.clip.json`, next to the video): every frame's camera and people
(a followed player is detection `t<track>` in every frame) and the tracks. The project keeps the
frame shown; drawings that follow someone carry `follow` (track spans, so a fix from one frame on
is a new span), and drawings with several points carry `follow_points` (spans for each point,
in the order of `Annotation::pins`); they are moved with the players as the frame changes.

API: `find_shot`, `make_clip` (slow: runs the models), `open_clip`, `clip_frame`, `clip_info`,
`follow_player` (`point: i` for one point, with `stop` to leave it on the pitch), `export_clip`,
`track_candidates`, `fix_track` (`{"kind": "join", "track", "into"}`, `{"kind": "swap", "a",
"b", "from"}`, `{"kind": "split", "track", "from"}`), `remove_track_fix`, `retrack_clip`; a route is `add_annotation` with `{"type": "trail", "follow":
[{"from": 0, "track": 7}], "from": <frame>}`. From the command line,

```powershell
.\target\release\football-notes.exe track match.mkv --from 75994 --to 76723 --out out\shot --follow 541,615 --label "Arsenal #41"
```

makes the same clip data in `out\shot`, a debug video with the pitch lines and every player's
track id (to check the camera and the ids), and with `--follow`, a clip project where a ring, a
label and a route follow the player nearest that pixel, exported as a video. `analysis.json`
there keeps what the models found, so a second run with other settings takes a minute.

How video stays quick: one `ffmpeg` process stays open per video and streams raw frames
(`media::FrameReader`), so a step forward costs about 3.5 ms instead of the ~200 ms it takes to
start ffmpeg and open a file. Frames already seen are kept in memory (about 640 MB), so stepping
back is instant; stepping back past them restarts a second earlier. Only the newest request is
decoded while you drag, on a thread of its own. Measured on a 65-minute 1080p50 recording on a
network share: a jump anywhere is 270–340 ms. GPU decoding (`-hwaccel cuda` / `d3d11va`) was
slower for single frames, and keyframe-only seeking was no faster, so neither is used.

Headless checks: `cargo test -p football-notes-gui` drives the real window (clicks, drags, keys)
and writes screenshots to `target/tmp/gui-*.png`. With `FOOTBALL_NOTES_LONG_VIDEO=<path>`,
`cargo test -p football-notes-gui --release -- --ignored --nocapture` also times scrubbing on a
long recording.

The README pictures come from
`cargo test -p football-notes-gui --release -- --ignored readme_screenshots`, which writes
`docs/images/`. The editor shot needs the local demo project on a broadcast frame
(`samples/projects/demo-0520.fnotes.json`, git-ignored) and is skipped without it; the other
three use a pitch drawn by the test.

Before a commit:

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Debug builds keep line numbers for our crates and no debug info for dependencies
(`[profile.dev]` in `Cargo.toml`); a full test build is about 4 GB. Cargo never deletes old
builds, so `target\debug` grows over time: `cargo clean --profile dev` clears it.

## Making a release

Only for a release you decide to make. `./scripts/package-release.ps1` builds the workspace and
writes `target\package\football-notes-<version>-windows-x64.zip`: both programs, `DirectML.dll`,
the licence, `packaging\README.txt` and `packaging\THIRD-PARTY-NOTICES.txt` (with every Rust
library and its licence added), and no models. Tag the commit `v<version>`, push the tag, and
attach the zip to a GitHub release (`gh release create`). The models stay in their own
`models-N` release (above); a release only needs a new one when the models change. Delete
`target\package` afterwards.
