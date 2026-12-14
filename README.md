<p align="center">
  <img src="apps/gui/assets/icon.png" width="128" height="128" alt="football-notes icon: a tactics board with a circle, an arrow and a cross">
</p>

<h1 align="center">football-notes</h1>

<p align="center">
  <strong>Draw on football broadcast frames and clips, in the camera's perspective.</strong><br>
  Rings, passes, runs, zones and names that sit on the grass, follow the players and export as
  pictures, galleries or video.
</p>

<p align="center">
  <a href="LICENSE"><img alt="Licence: AGPL v3 or later" src="https://img.shields.io/badge/licence-AGPL--3.0--or--later-blue"></a>
  <a href="https://github.com/randomcrit2020/football-notes/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/randomcrit2020/football-notes?label=download"></a>
  <img alt="Platform: Windows 10 and 11, 64-bit" src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6">
  <img alt="Written in Rust" src="https://img.shields.io/badge/made%20with-Rust-B7410E">
  <img alt="API: MCP and HTTP" src="https://img.shields.io/badge/API-MCP%20%2B%20HTTP-6f42c1">
</p>

<p align="center">
  <a href="#what-it-does">What it does</a> ·
  <a href="#install">Install</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#your-first-picture">First picture</a> ·
  <a href="#command-line-and-api">Command line and API</a> ·
  <a href="#licence-and-credits">Licence</a>
</p>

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
- **Draws:** rings (a click on a player fits one around them), vision cones (where a player is
  looking or scanning, turned and widened by dragging or by typed degrees), text painted on the
  grass (as PRESS, sized and turned in metres and degrees), pass / run / dribble arrows,
  zones, links, distances, labels that snap to rings, spotlights and freehand. Right-click
  anything for its options; Ctrl+C / Ctrl+V copies drawings, even into another picture. A new
  drawing starts with the style of the last one of its kind, Ctrl+Shift+C / Ctrl+Shift+V copies
  a style from one drawing to others, and every slider has a box to type the exact number.
- **Exports** PNG and JPEG, galleries for an article (captions, alt text, a contact sheet), and
  layered web pages where labels stay real text.
- **Works from video:** scrub a full match frame by frame and take moments straight into a
  gallery, or make a clip of a camera shot: every drawing stays on the grass as the camera moves, and
  rings, arrows, links and zone corners put on players follow them as it plays (each point set
  to follow a player or stay on the pitch), their route is painted on the grass behind them,
  a click on a player fixes the tracking where it lost or swapped them, and the clip exports
  as an MP4.
- **Has an API:** every command is available over MCP and HTTP, so an agent can draw in the
  window while you watch.

| Fixing the camera by hand | Naming players from the line-up |
|---|---|
| ![The Camera tool: pitch lines where the camera puts them, the keypoints found, and the handles to turn a line](docs/images/camera.png) | ![Rings with name labels, a run arrow, the line-up in the players list and a hover tag over a player](docs/images/players.png) |

![The "?" panel listing every feature and shortcut](docs/images/help.png)

<sub>These three use a pitch drawn by the screenshot script, not footage.</sub>

## Install

For Windows 10 and 11 (64-bit). Nothing else to install.

1. Download **football-notes-0.1.0-windows-x64.zip** from the
   [latest release](https://github.com/randomcrit2020/football-notes/releases/latest).
2. Right-click the zip, choose **Extract All…**, and pick where to keep it (Documents is fine).
3. Open the `football-notes` folder and double-click **football-notes-gui.exe**.
4. The first time, the app offers to download its AI models (766 MB, once): click **Download**.

The first time, Windows may say "Windows protected your PC", because this free app isn't signed
by a company. Click **More info**, then **Run anyway**.

Pictures, drawing and saving work while the models download, or without them; Find the camera
and Find players need them. They go in a `models` folder next to the app, and each file is
checked before it is used. Any graphics card with DirectX 12 runs them; without one they run,
more slowly, on the processor. Pin the app to the taskbar or Start to open it again.

**Videos (optional).** Pictures work straight away. To open videos the app uses the free tool
ffmpeg: open PowerShell from the Start menu, paste this line, press Enter, then restart
football-notes.

```powershell
winget install --id Gyan.FFmpeg -e
```

**Updating.** Download the new zip and replace the folder, keeping the `models` folder (the app
downloads models again only when a release needs new ones). Your projects are saved next to your
pictures, not in the app's folder.

## Build from source

To build it yourself or change it. The code is cross-platform Rust, but only Windows 10 and 11
are tested. Most of the time goes on downloads and the first compile.

### What you end up with

These are the files the app needs to run, about 0.9 GB:

| File | Size | What it is |
|---|---|---|
| `football-notes-gui.exe` | 79 MB | the editor (ONNX Runtime, the AI inference library, is built into it) |
| `DirectML.dll` | 18 MB | runs the models on any DirectX 12 GPU; placed next to the program by the build |
| `models\` (5 files) | 766 MB | the AI models, downloaded by the app: pitch calibration 528 MB, player detection 112 MB, player masks 126 MB |
| `football-notes.exe` | 36 MB | optional: command line, MCP and HTTP API |

Optional extras:

| What | Size | Needed for |
|---|---|---|
| [ffmpeg](https://ffmpeg.org/download.html) on `PATH` | 0.2–0.7 GB depending on the build | opening videos and taking frames from them |
| CUDA: `onnxruntime_providers_cuda.dll` + NVIDIA's CUDA 13 and cuDNN 9 libraries | 0.1 GB + 1.5 GB | faster inference on NVIDIA cards (DirectML already works on them) |

### What you need to build it

These are only needed to build the app and make the models. Once the files above are in their
own folder (step 6), all of them can be deleted or uninstalled.

| Tool | Version | Disk | Used for |
|---|---|---|---|
| [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), "Desktop development with C++" | 2022 or later | about 3 GB | the linker and Windows SDK that Rust uses on Windows |
| [Rust](https://rustup.rs) (rustup, MSVC toolchain) | 1.85 or later | about 2.5 GB with the downloaded crates | compiling the app |
| [Git](https://git-scm.com) | any | 0.3 GB | getting the code and the model sources |
| [uv](https://docs.astral.sh/uv/) (optional) | 0.5 or later | about 2 GB while exporting (Python 3.12, PyTorch CPU, checkpoints) | only to make the models yourself instead of downloading them |
| build output (`target\release`) | | 2.6 GB | made by `cargo build --release` |

### 1. Install the tools

With winget, in PowerShell (one line each):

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
winget install --id astral-sh.uv -e
```

```powershell
winget install --id Gyan.FFmpeg -e
```

The last one (ffmpeg) is only for video. Close and reopen PowerShell so the new `PATH` is
picked up, then check each one answers:

```powershell
rustup default stable-msvc; rustc --version; git --version; uv --version; ffmpeg -version
```

### 2. Get the code and build the release

```powershell
git clone https://github.com/randomcrit2020/football-notes.git
cd football-notes
cargo build --release
```

The first build downloads the Rust crates and ONNX Runtime and compiles the GUI toolkit:
3 to 10 minutes depending on the machine. It writes `football-notes-gui.exe`,
`football-notes.exe` and `DirectML.dll` to `target\release\`. If it stops with
`link.exe not found`, the C++ build tools from step 1 are missing.

### 3. Get the models

The model files are not in the repository. The simplest way: run the app, which offers to
download the converted files (766 MB) from the project's
[models release](https://github.com/randomcrit2020/football-notes/releases/tag/models-1),
or from the command line:

```powershell
.\target\release\football-notes.exe models --download
```

Or make them yourself from the authors' checkpoints, under their own licences (see
[Licence and credits](#licence-and-credits)). This needs uv (step 1); these commands download
the checkpoints (about 750 MB) and convert them into `models\`. Run them from the repository
folder:

```powershell
# Pitch calibration (PnLCalib): models\pnlcalib\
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

Check that the five files are there (sizes in MB):

```powershell
Get-ChildItem models -Recurse -Filter *.onnx | Select-Object Name, @{n='MB'; e={[int]($_.Length / 1MB)}}
```

You should see `pnlcalib_kp.onnx` and `pnlcalib_lines.onnx` (252 each), `yolo26l-seg.onnx`
(107), `sam2_encoder.onnx` (104) and `sam2_decoder.onnx` (16). `models.toml` has the size and
sha256 of each downloaded checkpoint.

### 4. Run

```powershell
.\target\release\football-notes-gui.exe
```

Or open something straight away: `football-notes-gui.exe frame.png`, a `.fnotes.json`
project, a gallery folder or a video. Without the models the editor still opens pictures and
draws flat on the screen.

### 5. CUDA (optional)

DirectML works on any DirectX 12 GPU (NVIDIA, AMD, Intel) with nothing more to install. On
NVIDIA cards CUDA is faster. Install NVIDIA's libraries into a `.cuda` folder in the
repository, without admin rights:

```powershell
uv pip install --target .cuda nvidia-cuda-runtime nvidia-cublas nvidia-cufft nvidia-cudnn-cu13
```

The app finds a `.cuda` folder next to it or in any folder above it. It uses CUDA if it can
load it, then DirectML, then the CPU; `--device cuda|directml|cpu` picks one.

### 6. Put the app in its own folder (optional)

To keep only what runs, copy the app and the models into one folder; the app finds `models\`
next to itself:

```powershell
$app = "$HOME\football-notes"
New-Item -ItemType Directory -Force $app
Copy-Item target\release\football-notes-gui.exe, target\release\football-notes.exe, target\release\DirectML.dll $app
Copy-Item -Recurse models $app
```

For CUDA, also copy `target\release\onnxruntime_providers_cuda.dll`,
`target\release\onnxruntime_providers_shared.dll` and the `.cuda` folder. After that, the
repository folder, the build output and the build tools can all be removed.

### Updating

```powershell
git pull
cargo build --release
```

The models only need making again when `models.toml` changes.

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

`football-notes.exe`, next to the app, runs the same commands without the window. From
PowerShell in the app's folder:

```powershell
.\football-notes.exe calibrate frame.png --project-dir projects
.\football-notes.exe render projects\frame.fnotes.json -o frame-marked.png
.\football-notes.exe serve --port 7878            # HTTP API and MCP at /mcp
claude mcp add football-notes -- C:\path\to\football-notes.exe mcp
```

`football-notes.exe schema` lists every command with its JSON arguments. The editor can serve
the same API on the open picture with `--api PORT`. More in
[docs/dev-setup.md](docs/dev-setup.md): galleries, web export, match data, fonts, video, and
how each part works.

Broadcast footage is copyrighted: keep any you work with in `samples/`, which git ignores.

## Licence and credits

The app icon (`apps/gui/assets`) is part of football-notes and under the same licence.

football-notes is free software under the [GNU AGPL v3 or later](LICENSE).

The models keep their own licences (see `models.toml`). The app downloads them, converted to
ONNX, from the [models release](https://github.com/randomcrit2020/football-notes/releases/tag/models-1):

| Model | Use | Licence |
|---|---|---|
| [PnLCalib](https://github.com/mguti97/PnLCalib) (Gutiérrez-Pérez & Agudo) | pitch calibration | weights CC BY 4.0 |
| [Ultralytics YOLO26](https://github.com/ultralytics/ultralytics) | players and ball | AGPL-3.0 |
| [SAM 2.1](https://github.com/facebookresearch/sam2) (Meta AI) | player masks | Apache-2.0 |

Google Fonts are downloaded on first use with their licence files.
