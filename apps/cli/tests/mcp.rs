//! `football-notes mcp` end to end: the real binary over stdio, JSON-RPC line by line, building
//! a broadcast-style markup on a synthetic calibrated frame (no models needed).

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use football_notes_core::Camera;
use football_notes_core::document::{Calibration, Document, Media, MediaKind};
use nalgebra::{Point3, Vector2};
use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    fn start(project: &Path) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_football-notes"))
            .args(["mcp", "--preview-width", "320", "--project"])
            .arg(project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start football-notes mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client { child, stdin, stdout, next: 0 }
    }

    fn notify(&mut self, method: &str) {
        writeln!(self.stdin, "{}", json!({"jsonrpc": "2.0", "method": method})).unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        writeln!(self.stdin, "{}", json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params})).unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "server closed");
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == self.next {
                return msg;
            }
        }
    }

    /// Calls a tool; returns (is_error, parsed text, has image).
    fn tool(&mut self, name: &str, args: Value) -> (bool, Value, bool) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let result = &r["result"];
        let content = result["content"].as_array().unwrap_or_else(|| panic!("{name}: {r}"));
        let text = content.iter().find(|c| c["type"] == "text").and_then(|c| c["text"].as_str()).unwrap_or("");
        let parsed = serde_json::from_str(text).unwrap_or(Value::String(text.into()));
        let image = content.iter().any(|c| c["type"] == "image" && c["mimeType"] == "image/jpeg");
        (result["isError"] == true, parsed, image)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn project(dir: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    image::RgbImage::from_pixel(960, 540, image::Rgb([60, 140, 60])).save(dir.join("frame.png")).unwrap();
    let camera = Camera::look_at(Point3::new(-8.0, -62.0, 21.0), Point3::new(-30.0, 2.0, 0.0), 1050.0, Vector2::new(480.0, 270.0));
    let doc = Document {
        media: Some(Media { path: "frame.png".into(), kind: MediaKind::Image, frame_time: None, source: None }),
        calibration: Some(Calibration { model: "manual".into(), image_size: [960, 540], camera, rms_error: 0.0 }),
        ..Document::default()
    };
    let path = dir.join("mcp.fnotes.json");
    doc.save(&path).unwrap();
    path
}

#[test]
fn an_agent_builds_a_markup_over_mcp() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mcp-{}", std::process::id()));
    let path = project(&dir);
    let mut c = Client::start(&path);

    let init = c.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}));
    assert_eq!(init["result"]["serverInfo"]["name"], "football-notes");
    assert!(init["result"]["instructions"].as_str().unwrap().contains("pitch"));
    c.notify("notifications/initialized");

    let tools = c.request("tools/list", json!({}));
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), football_notes_api::catalog::tools().len());
    let add = tools.iter().find(|t| t["name"] == "add_annotation").unwrap();
    assert!(add["inputSchema"]["$defs"]["Arrow"].is_object());
    assert_eq!(tools.iter().find(|t| t["name"] == "list_detections").unwrap()["annotations"]["readOnlyHint"], true);

    // Ring, label, run and pass around a "player" at (-30, -10).
    let (err, v, image) = c.tool("add_annotation", json!({"annotation": {"type": "ellipse", "center": [-30, -10], "style": {"color": "#F2C230", "width": 0.16}}}));
    assert!(!err && image, "a change returns a preview: {v}");
    assert_eq!(v["id"], "e1");
    let label = json!({"annotation": {"type": "label", "text": "(10) K. Mbappé", "target": [-30, -10], "layer": "top", "style": {"color": "#F2C230"}}});
    assert!(!c.tool("add_annotation", label).0);
    assert!(!c.tool("add_annotation", json!({"annotation": {"id": "run", "type": "arrow", "start": [-29, -10], "end": [-18, -4], "line": "dashed"}})).0);
    assert!(!c.tool("add_annotation", json!({"annotation": {"id": "pass", "type": "arrow", "start": [-40, -18], "end": [-18, -4], "lift": 3, "style": {"width": 0.15}}})).0);
    let (err, v, _) = c.tool("update_annotation", json!({"id": "pass", "patch": {"style": {"color": "#FF6B6B"}}}));
    assert!(!err, "{v}");

    // Mistakes come back as tool errors the agent can read, and change nothing.
    let (err, v, _) = c.tool("add_annotation", json!({"annotation": {"type": "zone", "points": [[0, 0]]}}));
    assert!(err && v.as_str().unwrap().contains("three points"), "{v}");
    let unknown = c.request("tools/call", json!({"name": "teleport", "arguments": {}}));
    assert!(unknown["error"].is_object());

    // Queries return no image; undo/redo do.
    let (_, v, image) = c.tool("list_annotations", json!({}));
    assert!(!image);
    assert_eq!(v["annotations"].as_array().unwrap().len(), 4);
    let (_, v, image) = c.tool("undo", json!({}));
    assert!(v["changed"] == true && image);
    assert!(!c.tool("redo", json!({})).0);

    let out = dir.join("markup.png");
    let (err, v, image) = c.tool("render", json!({"path": out}));
    assert!(!err && image, "{v}");
    assert_eq!(image::image_dimensions(&out).unwrap(), (960, 540));
    let (err, _, _) = c.tool("save_project", json!({}));
    assert!(!err);
    let saved = Document::load(&path).unwrap();
    assert_eq!(saved.annotations.len(), 4);
    assert_eq!(saved.annotation("pass").unwrap().style.color.to_hex(), "#FF6B6B");
}
