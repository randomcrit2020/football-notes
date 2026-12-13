# football-notes

Mark up football broadcast frames with drawings that sit on the pitch: rings around players,
pass and run arrows, zones, distances and name labels, all in the camera's perspective. The
camera is found from the pitch lines, the players are found and split into teams, and the
drawings follow the grass and go under or over the players.

![The editor on a Premier League frame: rings, labels, arrows and a distance drawn on the pitch](docs/images/editor.jpg)

<sub>Broadcast frame: Manchester City v Chelsea, BBC. Shown to illustrate the software's analysis
drawings; all rights stay with their owners.</sub>

## What it does

- **Finds the camera** from the pitch markings (PnLCalib). Drawings are made in metres on the
  pitch, so a 2 m ring looks right near the camera and far away. If a line is slightly off, the
  Camera tool lets you move points or turn and shift pitch lines by hand.
- **Finds the players** (YOLO26-seg and SAM 2.1), masks them so drawings can pass under their
  feet, and sorts them into teams by shirt colour.
- **Knows who they are:** load a TheAnalyst (Opta) match file or paste a line-up, click a
  player, pick their name; labels write "(17) E. Fernández" in your template and font (any
  installed font or Google Font).
- **Draws:** rings (a click on a player fits one around them), pass / run / dribble arrows,
  zones, links, distances, labels that snap to rings, spotlights and freehand. Right-click
  anything for its options; Ctrl+C / Ctrl+V copies drawings, even into another picture.
- **Exports** PNG and JPEG, galleries for an article (captions, alt text, a contact sheet), and
  layered web pages where labels stay real text.
- **Works from video:** scrub a full match frame by frame and take moments straight into a
  gallery.
- **Has an API:** every command is available over MCP and HTTP, so an agent can draw in the
  window while you watch.

| Fixing the camera by hand | Naming players from the line-up |
|---|---|
| ![The Camera tool: pitch lines where the camera puts them, the keypoints found, and the handles to turn a line](docs/images/camera.png) | ![Rings with name labels, a run arrow, the line-up in the players list and a hover tag over a player](docs/images/players.png) |

![The "?" panel listing every feature and shortcut](docs/images/help.png)

<sub>These three use a pitch drawn by the screenshot script, not footage.</sub>

## Install

football-notes is built from source. It is developed and tested on Windows 10/11; the code is
cross-platform Rust, but other systems are untested.

### Requirements

| | |
|---|---|
| System | Windows 10 or 11, 64-bit |
| Disk | about 8 GB: Rust build files 5 GB, the one-off model export 2 GB, the models 0.7 GB (CUDA adds 1.5 GB) |
| GPU | optional: any DirectX 12 GPU (DirectML), or NVIDIA with CUDA 13; otherwise the CPU |
| Network | for the first build (Rust crates, ONNX Runtime) and the model downloads |

### 1. Install the dependencies

| Dependency | Version | Used for |
|---|---|---|
| [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), "Desktop development with C++" | 2022 or later | the MSVC linker and Windows SDK Rust builds with |
| [Rust](https://rustup.rs) via rustup | 1.85 or later (edition 2024), MSVC toolchain | building the app |
| [Git](https://git-scm.com) | any | getting the code and the model sources |
| [ffmpeg](https://ffmpeg.org/download.html) | 6 or later, on `PATH` | opening videos and taking frames |
| [uv](https://docs.astral.sh/uv/) | 0.5 or later | the Python model-export scripts; uv fetches Python 3.12 and PyTorch (CPU) by itself |

With winget, in a PowerShell window:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

```powershell
winget install --id Rustlang.Rustup -e
```

```powershell
winget install --id Git.Git -e
```

```powershell
winget install --id Gyan.FFmpeg -e
```

```powershell
winget install --id astral-sh.uv -e
```

Close and reopen PowerShell so the new `PATH` is picked up, then check each one answers:

```powershell
rustup default stable-msvc; rustc --version; git --version; ffmpeg -version; uv --version
```

### 2. Get the code and build

```powershell
git clone https://github.com/randomcrit2020/football-notes.git
cd football-notes
cargo build --release
```

The first build downloads the Rust crates and ONNX Runtime and compiles the GUI toolkit (Rune):
5 to 10 minutes. You get `target\release\football-notes-gui.exe` (the editor) and
`target\release\football-notes.exe` (command line, MCP and HTTP). If the link step fails with
`link.exe not found`, the C++ build tools from step 1 are missing.

### 3. Get the models

The model weights are not in the repository: they come from their authors under their own
licences (see [Licence and credits](#licence-and-credits)). These commands download them (about
750 MB of weights, plus about 1 GB of Python packages the first time) and write the ONNX files
into `models\`. Run them from the repository folder:

```powershell
# Pitch calibration (PnLCalib): models\pnlcalib\pnlcalib_kp.onnx and pnlcalib_lines.onnx
git clone https://github.com/mguti97/PnLCalib tools/export/.cache/PnLCalib
uv run --project tools/export tools/export/export_pnlcalib.py

# Players (YOLO26-seg and SAM 2.1): models\yolo26\ and models\sam2\
New-Item -ItemType Directory -Force tools/export/.cache/weights
Invoke-WebRequest https://github.com/ultralytics/assets/releases/download/v8.4.0/yolo26l-seg.pt -OutFile tools/export/.cache/weights/yolo26l-seg.pt
Invoke-WebRequest https://dl.fbaipublicfiles.com/segment_anything_2/092824/sam2.1_hiera_tiny.pt -OutFile tools/export/.cache/weights/sam2.1_hiera_tiny.pt
git clone --depth 1 https://github.com/facebookresearch/sam2 tools/export/.cache/sam2
uv run --project tools/export tools/export/export_yolo.py
uv run --project tools/export tools/export/export_sam2.py
```

Check that the five files are there:

```powershell
Get-ChildItem models -Recurse -Filter *.onnx | Select-Object FullName, Length
```

`models.toml` has the size and sha256 of each source checkpoint, to check a download. The
`tools/export/.cache` and `tools/export/.venv` folders (2 GB together) can be deleted afterwards.

The editor looks for `models\` in the current folder, then in the folders above the program,
so running it from the repository works; `--models DIR` points it elsewhere. Without the
models you can still open pictures and draw flat on the screen.

### 4. GPU (optional)

- **DirectML** (any DirectX 12 GPU: NVIDIA, AMD, Intel) works with no extra installs.
- **CUDA** (NVIDIA, faster) needs the CUDA 13 runtime and cuDNN 9. NVIDIA's wheels install
  into a git-ignored folder, without admin rights:

```powershell
uv pip install --target .cuda nvidia-cuda-runtime nvidia-cublas nvidia-cufft nvidia-cudnn-cu13
```

```powershell
$env:PATH = "$((Resolve-Path .cuda\nvidia\cu13\bin\x86_64).Path);$((Resolve-Path .cuda\nvidia\cudnn\bin).Path);$env:PATH"
```

The second line puts the DLLs on `PATH` for that PowerShell window. The app picks the fastest
provider it can load (CUDA, then DirectML, then CPU); `--device cuda|directml|cpu` forces one.

### 5. Run

```powershell
.\target\release\football-notes-gui.exe
```

Or open something straight away: `football-notes-gui.exe frame.png`, a `.fnotes.json` project,
a gallery folder or a video.

### Updating

```powershell
git pull
cargo build --release
```

The models only need exporting again when `models.toml` changes.
## Your first picture

1. **Open…** a frame (PNG or JPEG), a video, or drop one on the window.
2. **Find the camera** (Frame, in the right panel). The pitch lines are matched; drawings now
   sit on the grass. Press C to see the fit and fix it if a line is off.
3. **Find players** (same panel). Everyone is outlined and sorted into teams. Click a player to change their
   team, or load a match file / paste a line-up to name them.
4. **Draw.** R for a ring (click a player), A for a run, P for a pass, T for a label. Drag the
   dots to adjust, right-click for options, press ? for every shortcut.
5. **Ctrl+S** saves the project (`.fnotes.json` next to the picture), **Ctrl+E** exports.

## Command line and API

```powershell
.\target\release\football-notes.exe calibrate frame.png --project-dir projects
.\target\release\football-notes.exe render projects\frame.fnotes.json -o frame-marked.png
.\target\release\football-notes.exe serve --port 7878            # HTTP API and MCP at /mcp
claude mcp add football-notes -- C:\path\to\football-notes.exe mcp
```

`football-notes.exe schema` lists every command with its JSON arguments. The editor can serve
the same API on the open picture with `--api PORT`. More in
[docs/dev-setup.md](docs/dev-setup.md): galleries, web export, match data, fonts, video, and
how each part works.

## Development

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

`cargo test -p football-notes-gui` drives the real window headless and writes screenshots to
`target/tmp/`. The README pictures come from
`cargo test -p football-notes-gui --release -- --ignored readme_screenshots`.

Broadcast footage is copyrighted: keep it in `samples/`, which git ignores.

## Licence and credits

football-notes is free software under the [GNU AGPL v3 or later](LICENSE).

The models are downloaded from their authors and keep their own licences (see `models.toml`):

| Model | Use | Licence |
|---|---|---|
| [PnLCalib](https://github.com/mguti97/PnLCalib) (Gutiérrez-Pérez & Agudo) | pitch calibration | weights CC BY 4.0 |
| [Ultralytics YOLO26](https://github.com/ultralytics/ultralytics) | players and ball | AGPL-3.0 |
| [SAM 2.1](https://github.com/facebookresearch/sam2) (Meta AI) | player masks | Apache-2.0 |

Google Fonts are downloaded on first use with their licence files.
