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

The GUI pins Rune to one `dev` revision and repeats Rune's `[patch.crates-io]` entries at the
same rev (see `poc/rune-viewport/Cargo.toml`). The first build compiles all of Rune and takes a
while. On Windows, debug builds need an 8 MiB main-thread stack for headless `--snap`
(`poc/rune-viewport/.cargo/config.toml`).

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
