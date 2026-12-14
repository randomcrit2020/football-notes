mod detect;
mod project;
mod track;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use football_notes_api::{App, Config, Shared};
use football_notes_render::{debug, image_from_pixmap, pixmap_from_image};
use football_notes_vision::calibrate::{self, Calibration, Failure, Options};
use football_notes_vision::pnlcalib::{Detections, PnlCalib};
use football_notes_vision::runtime::{self, Provider, Runtime};

#[derive(Parser)]
#[command(name = "football-notes", version, about = "Perspective-aware markup for football frames")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Device {
    Auto,
    Cuda,
    Directml,
    Cpu,
}

#[derive(Subcommand)]
enum Command {
    /// Find the pitch and the camera in one or more frames.
    Calibrate {
        /// Image files or folders of images.
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// Folder holding pnlcalib_kp.onnx and pnlcalib_lines.onnx (default: `models/pnlcalib`
        /// here or next to the program).
        #[arg(long)]
        models: Option<PathBuf>,
        /// Write <stem>-overlay.png and <stem>.json here.
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Device::Auto)]
        device: Device,
        /// Skip the line refinement.
        #[arg(long)]
        no_lines: bool,
        /// Also write a <stem>.fnotes.json project (frame plus calibration) here for each
        /// calibrated frame.
        #[arg(long)]
        project_dir: Option<PathBuf>,
    },
    /// Run commands (a JSON command object or an array of them) on a project file: any command
    /// the API offers (see `schema`). All or nothing: if one fails, nothing is saved.
    Apply {
        project: PathBuf,
        /// JSON file with the commands; `-` reads standard input.
        commands: PathBuf,
        /// Write the result here instead of overwriting the project.
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[command(flatten)]
        models: ModelArgs,
    },
    /// MCP server on standard input/output: every command is a tool.
    Mcp {
        /// Project file to open first.
        #[arg(long)]
        project: Option<PathBuf>,
        #[command(flatten)]
        models: ModelArgs,
        /// Width of the preview images returned after changes; 0 turns them off.
        #[arg(long, default_value_t = 1280)]
        preview_width: u32,
    },
    /// HTTP server on localhost: the commands as JSON at /api and MCP at /mcp.
    Serve {
        #[arg(long, default_value_t = 7878)]
        port: u16,
        /// Project file to open first.
        #[arg(long)]
        project: Option<PathBuf>,
        #[command(flatten)]
        models: ModelArgs,
        #[arg(long, default_value_t = 1280)]
        preview_width: u32,
    },
    /// Print every command with its description and JSON argument schema.
    Schema,
    /// Whether the AI models are in place; `--download` fetches the missing ones (766 MB the
    /// first time) from the project's models release, each checked against its SHA-256.
    Models {
        /// Download what is missing.
        #[arg(long)]
        download: bool,
        /// The models folder (default: `models` here or next to the program).
        #[arg(long)]
        models: Option<PathBuf>,
    },
    /// Export a gallery: numbered images in gallery order, article.md/article.html and a
    /// contact sheet, into the gallery's export folder.
    ExportGallery {
        /// The `.fnotes-gallery.json` file or its folder.
        gallery: PathBuf,
        /// Output folder (default: the gallery's export setting, usually `export/`).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// png, jpeg or webp (default: the gallery's export setting).
        #[arg(long)]
        format: Option<String>,
        /// Scale wider images down to this width.
        #[arg(long)]
        max_width: Option<u32>,
        /// Also write each picture as a web page (layers, live text) and article-web.html.
        #[arg(long)]
        web: bool,
    },
    /// Write a project as a web page: the frame, SVG drawing layers, the players cut out, and
    /// labels as real text in their Google Font. A `.html` output is one self-contained file.
    ExportWeb {
        project: PathBuf,
        /// A folder (default `<project>-web/`) or a `.html` file.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Labels as glyph outlines (exactly the PNG's letters) instead of text.
        #[arg(long)]
        outlines: bool,
        /// Frame image format: jpeg (default), webp (lossless) or png.
        #[arg(long)]
        format: Option<String>,
        /// Scale the frame image down to this width (the drawings stay sharp).
        #[arg(long)]
        max_width: Option<u32>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Render a project's drawings over its frame to a PNG.
    Render {
        project: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        /// Player mask (white = player) so `under_players` drawings go beneath the players.
        /// Without one, a mask is made by keying out the grass colour.
        #[arg(long)]
        mask: Option<PathBuf>,
        /// Draw `under_players` drawings over everything (no automatic mask).
        #[arg(long)]
        no_occlusion: bool,
        /// Also write the mask that was used here (white = in front of the drawings).
        #[arg(long)]
        save_mask: Option<PathBuf>,
        /// Extra font file to make available.
        #[arg(long)]
        font: Vec<PathBuf>,
    },
    /// Find the people and the ball in each project's frame, mask them, and split them into
    /// teams by shirt colour. Manual team fixes (locked detections) survive a re-run.
    Detect {
        #[arg(required = true)]
        projects: Vec<PathBuf>,
        #[command(flatten)]
        models: ModelArgs,
        /// Use YOLO's own masks instead of SAM 2.1.
        #[arg(long)]
        no_sam: bool,
        /// Write <stem>-players.png overlays here.
        #[arg(long)]
        overlay_dir: Option<PathBuf>,
    },
    /// Make a clip of one shot of a video, as the app does: the camera in every frame and the
    /// players followed through it (<out>/<video>-<from>-<to>.clip.json, which the app opens). Writes a
    /// debug video with the pitch lines and player track ids, and with --follow, a clip project
    /// where a ring, a label and the route painted on the grass follow that player, as a video.
    Track {
        video: PathBuf,
        /// First frame of the shot.
        #[arg(long)]
        from: u64,
        /// Last frame of the shot (included).
        #[arg(long)]
        to: u64,
        #[arg(long, default_value = "track-out")]
        out: PathBuf,
        /// Follow the player nearest this pixel (x,y) in the first frame.
        #[arg(long)]
        follow: Option<String>,
        /// Follow this track id (from the debug video).
        #[arg(long)]
        follow_track: Option<usize>,
        /// Label for the followed player.
        #[arg(long)]
        label: Option<String>,
        /// Analyse again even when <out>/analysis.json is for the same frames.
        #[arg(long)]
        redo: bool,
        #[command(flatten)]
        models: ModelArgs,
    },
    /// Convert image pixels to pitch metres (on the grass) using a project's calibration.
    Locate {
        project: PathBuf,
        /// Pixel coordinates as x,y pairs, e.g. 648,610 900,590.
        #[arg(required = true)]
        pixels: Vec<String>,
    },
}

#[derive(clap::Args)]
struct ModelArgs {
    /// Folder holding pnlcalib/, yolo26/ and sam2/ (default: `models` here or next to the
    /// program).
    #[arg(long)]
    models: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Device::Auto)]
    device: Device,
}

impl ModelArgs {
    fn config(&self, cuda_dirs: &[PathBuf], preview_width: u32) -> Config {
        Config { models: self.models.clone().unwrap_or_else(find_models), providers: providers_for(self.device, cuda_dirs), preview_width }
    }
}

/// The AI models: `models/` here, next to the program or above it (so an MCP client can start it
/// from anywhere), or where `models --download` put them.
fn find_models() -> PathBuf {
    football_notes_api::fetch::find()
}

/// `models`: says whether the AI models are in place and, with `download`, fetches what is
/// missing from the project's models release.
fn models_command(dir: Option<PathBuf>, download: bool) -> Result<()> {
    use football_notes_api::fetch;
    let dir = dir.unwrap_or_else(find_models);
    let missing = fetch::missing(&dir);
    if missing.is_empty() {
        println!("The AI models are in {}.", dir.display());
        return Ok(());
    }
    println!("{} of {} model files missing from {} ({} to download).", missing.len(), fetch::FILES.len(), dir.display(), fetch::megabytes(fetch::bytes(&missing)));
    if !download {
        println!("Run `football-notes models --download` to fetch them.");
        return Ok(());
    }
    let start = Instant::now();
    let mut shown = 0u64;
    fetch::download(&dir, &missing, &mut |done, total| {
        if done == total || done - shown >= 25_000_000 {
            shown = done;
            eprint!("\r{} of {} ", fetch::megabytes(done), fetch::megabytes(total));
        }
        true
    })
    .map_err(|e| anyhow::anyhow!(e))?;
    eprintln!();
    println!("Downloaded and checked in {:.0} s: the AI models are in {}.", start.elapsed().as_secs_f64(), dir.display());
    Ok(())
}

fn shared(config: Config, project: Option<&Path>) -> Result<Shared> {
    let mut app = App::new(config);
    if let Some(p) = project {
        app.open(p)?;
    }
    Ok(Arc::new(Mutex::new(app)))
}

fn main() -> Result<()> {
    // SAFETY: first thing in main, no other threads yet.
    let cuda_dirs = unsafe { runtime::add_local_cuda_to_path(&std::env::current_exe()?) };
    let cuda_dirs = if cuda_dirs.is_empty() { unsafe { runtime::add_local_cuda_to_path(&std::env::current_dir()?) } } else { cuda_dirs };
    let cli = Cli::parse();
    match cli.command {
        Command::Apply { project, commands, output, models } => project::apply(App::new(models.config(&cuda_dirs, 0)), &project, &commands, output.as_deref()),
        Command::Mcp { project, models, preview_width } => {
            let app = shared(models.config(&cuda_dirs, preview_width), project.as_deref())?;
            tokio::runtime::Runtime::new()?.block_on(football_notes_api::mcp::serve_stdio(app))
        }
        Command::Serve { port, project, models, preview_width } => {
            let app = shared(models.config(&cuda_dirs, preview_width), project.as_deref())?;
            tokio::runtime::Runtime::new()?.block_on(football_notes_api::http::serve(app, port))
        }
        Command::ExportWeb { project, output, outlines, format, max_width, title } => {
            let mut app = App::new(football_notes_api::Config { models: PathBuf::from("models"), providers: &[], preview_width: 0 });
            let fail = |e: football_notes_api::ApiError| anyhow::anyhow!(e.message);
            app.call("open_project", serde_json::json!({"path": project}), false).map_err(fail)?;
            let mut args = serde_json::json!({"text": if outlines { "outlines" } else { "text" }});
            for (k, v) in [("path", output.map(|p| serde_json::json!(p))), ("format", format.map(|f| serde_json::json!(f.to_ascii_lowercase()))), ("max_width", max_width.map(|w| serde_json::json!(w))), ("title", title.map(|t| serde_json::json!(t)))] {
                if let Some(v) = v {
                    args[k] = v;
                }
            }
            let out = app.call("export_web", args, false).map_err(fail)?.value;
            for f in out["files"].as_array().into_iter().flatten() {
                println!("{} {}", if out["written"] == true { "wrote    " } else { "unchanged" }, f.as_str().unwrap_or_default());
            }
            for f in out["fonts"].as_array().into_iter().flatten() {
                println!("font: {} {}{}", f["family"].as_str().unwrap_or_default(), f["weight"], if f["google"] == true { " (Google Fonts)" } else { " (installed: readers need it too)" });
            }
            for s in out["skipped"].as_array().into_iter().flatten() {
                eprintln!("  skipped drawing {}: {}", s["id"].as_str().unwrap_or("?"), s["reason"].as_str().unwrap_or(""));
            }
            Ok(())
        }
        Command::ExportGallery { gallery, dir, format, max_width, web } => {
            let mut app = App::new(football_notes_api::Config { models: PathBuf::from("models"), providers: &[], preview_width: 0 });
            let fail = |e: football_notes_api::ApiError| anyhow::anyhow!(e.message);
            app.call("open_gallery", serde_json::json!({"path": gallery}), false).map_err(fail)?;
            let mut args = serde_json::json!({});
            if let Some(d) = dir {
                args["dir"] = serde_json::json!(d);
            }
            if let Some(f) = format {
                args["format"] = serde_json::json!(f.to_ascii_lowercase());
            }
            if let Some(w) = max_width {
                args["max_width"] = serde_json::json!(w);
            }
            if web {
                args["web"] = serde_json::json!(true);
            }
            let out = app.call("export_gallery", args, false).map_err(fail)?.value;
            let mut errors = 0;
            for f in out["files"].as_array().into_iter().flatten() {
                match (f["file"].as_str(), f["error"].as_str()) {
                    (Some(file), _) => println!("{} {file}", if f["written"] == true { "wrote    " } else { "unchanged" }),
                    (_, Some(e)) => {
                        errors += 1;
                        eprintln!("{}: {e}", f["id"].as_str().unwrap_or("?"));
                    }
                    _ => {}
                }
                for s in f["skipped"].as_array().into_iter().flatten() {
                    eprintln!("  skipped drawing {}: {}", s["id"].as_str().unwrap_or("?"), s["reason"].as_str().unwrap_or(""));
                }
            }
            for key in ["article", "contact_sheet"] {
                if let Some(v) = out.get(key) {
                    println!("{key}: {}", v.get("html").or(v.get("file")).and_then(|x| x.as_str()).unwrap_or_default());
                }
            }
            if let Some(w) = out["article"]["web"].as_str() {
                println!("web article: {w}");
            }
            if errors > 0 {
                anyhow::bail!("{errors} entries failed");
            }
            Ok(())
        }
        Command::Models { download, models } => models_command(models, download),
        Command::Schema => {
            let out = serde_json::json!({"about": football_notes_api::INSTRUCTIONS, "commands": football_notes_api::catalog::tools()});
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Command::Render { project, output, mask, no_occlusion, save_mask, font } => project::render(&project, &output, mask.as_deref(), !no_occlusion, save_mask.as_deref(), &font),
        Command::Locate { project, pixels } => project::locate(&project, &pixels),
        Command::Track { video, from, to, out, follow, follow_track, label, redo, models } => {
            let follow = follow
                .map(|s| -> Result<[f64; 2]> {
                    let (x, y) = s.split_once([',', ' ']).context("--follow takes x,y")?;
                    Ok([x.trim().parse()?, y.trim().parse()?])
                })
                .transpose()?;
            track::run(track::Args {
                video,
                from,
                to,
                out,
                follow,
                follow_track,
                label,
                models: models.models.clone().unwrap_or_else(find_models),
                providers: providers_for(models.device, &cuda_dirs),
                redo,
            })
        }
        Command::Detect { projects, models, no_sam, overlay_dir } => detect::run(App::new(models.config(&cuda_dirs, 0)), &projects, !no_sam, overlay_dir.as_deref()),
        Command::Calibrate { images, models, out_dir, device, no_lines, project_dir } => {
            let providers = providers_for(device, &cuda_dirs);
            let models = match models {
                Some(m) => m,
                None => {
                    let dir = find_models();
                    if !football_notes_api::fetch::missing(&dir).is_empty() {
                        bail!("the AI models aren't downloaded yet: run `football-notes models --download` first");
                    }
                    dir.join("pnlcalib")
                }
            };
            run_calibrate(&images, &models, out_dir.as_deref(), project_dir.as_deref(), providers, !no_lines)
        }
    }
}

fn providers_for(device: Device, cuda_dirs: &[PathBuf]) -> &'static [Provider] {
    let providers: &[Provider] = match device {
        Device::Auto => runtime::default_providers(),
        Device::Cuda => &[Provider::Cuda],
        Device::Directml => &[Provider::DirectMl],
        Device::Cpu => &[Provider::Cpu],
    };
    if cuda_dirs.is_empty() && providers.contains(&Provider::Cuda) {
        eprintln!("note: no .cuda folder found; CUDA needs its DLLs on PATH (see docs/dev-setup.md)");
    }
    providers
}

/// Folders become the images inside them (png/jpg), sorted.
fn expand_images(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(p)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| f.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")))
                .collect();
            found.sort();
            out.extend(found);
        } else {
            out.push(p.clone());
        }
    }
    Ok(out)
}

fn run_calibrate(images: &[PathBuf], models: &Path, out_dir: Option<&Path>, project_dir: Option<&Path>, providers: &[Provider], lines: bool) -> Result<()> {
    let rt = Runtime::new()?;
    let t = Instant::now();
    let mut net = PnlCalib::load(&rt, models, providers).with_context(|| format!("loading models from {}", models.display()))?;
    eprintln!("models loaded on {:?} in {:.1}s", net.provider, t.elapsed().as_secs_f64());
    for dir in [out_dir, project_dir].into_iter().flatten() {
        std::fs::create_dir_all(dir)?;
    }
    let images = expand_images(images)?;
    let opts = Options { refine_with_lines: lines, ..Options::default() };
    let mut failures = 0;
    for path in &images {
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        let rgb = img.to_rgb8();
        let t = Instant::now();
        let det = net.detect(&rgb)?;
        let result = calibrate::calibrate(&det, rgb.dimensions(), opts);
        let elapsed = t.elapsed();

        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("frame");
        let summary = match &result {
            Ok(c) => {
                let p = c.camera.center;
                format!(
                    "ok  err {:5.2}px  ransac {:>2}  pts {:>2}  lines {}  f {:6.0}  cam ({:6.1},{:6.1},{:5.1})",
                    c.rms_error, c.ransac_threshold, c.inliers, c.lines_used, c.camera.focal, p.x, p.y, p.z
                )
            }
            Err(e) => {
                failures += 1;
                format!("--  {e}")
            }
        };
        println!(
            "{stem:<36} kp {:>2} ln {:>2}  {summary}  [{:.0} ms]",
            det.keypoints.len(),
            det.lines.len(),
            elapsed.as_secs_f64() * 1e3
        );
        if let Some(dir) = out_dir {
            write_outputs(dir, stem, path, &img, &det, &result)?;
        }
        if let (Some(dir), Ok(c)) = (project_dir, &result) {
            let file = dir.join(format!("{stem}.fnotes.json"));
            project::new_project(path, rgb.dimensions(), &det, c).save(&file)?;
        }
    }
    if failures == images.len() && images.len() == 1 {
        bail!("pitch not found");
    }
    Ok(())
}

fn write_outputs(dir: &Path, stem: &str, path: &Path, img: &image::DynamicImage, det: &Detections, result: &Result<Calibration, Failure>) -> Result<()> {
    let mut pm = pixmap_from_image(&img.to_rgba8());
    let segs: Vec<_> = det.lines.iter().map(|l| (l.a, l.b)).collect();
    debug::draw_segments(&mut pm, &segs, 3.0, [255, 0, 255, 200]);
    if let Ok(c) = result {
        debug::draw_pitch(&mut pm, &c.camera, 2.0, [255, 230, 0, 230]);
    }
    let pts: Vec<_> = det.keypoints.iter().map(|k| k.pos).collect();
    debug::draw_points(&mut pm, &pts, 6.0, [0, 220, 255, 255]);
    image_from_pixmap(&pm).save(dir.join(format!("{stem}-overlay.png")))?;
    let json = serde_json::json!({
        "image": path.display().to_string(),
        "size": [img.width(), img.height()],
        "detections": det,
        "calibration": result.as_ref().ok(),
        "projection": result.as_ref().ok().map(|c| c.camera.projection_matrix()),
        "failure": result.as_ref().err().map(|e| e.to_string()),
    });
    std::fs::write(dir.join(format!("{stem}.json")), serde_json::to_string_pretty(&json)?)?;
    Ok(())
}
