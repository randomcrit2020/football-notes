//! M0 gate: Rune as the football-notes viewport.
//!
//! - A producer thread pushes 1920x1080 RGBA frames at 50 fps through `Pixels::set_shared`
//!   (a sample frame with a moving bar, standing in for video scrub).
//! - A `canvas` overlay draws a dashed curved arrow and a translucent ellipse; drag the three
//!   handles (start, bend, end) to edit them.
//! - An HTTP endpoint changes the arrow from another thread through `AppHandle::update`:
//!   `curl http://127.0.0.1:7878/arrow/100/400/500/300/800/420`
//! - Headless: `cargo run -- --snap snap.png` (debug builds), plus `cargo test`.
//!
//! Usage: cargo run -- [frame.png]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rune::{AppSpec, Color, Cx, El, LineCap, Phase, Pixels, Shape, StrokeStyle, canvas, col, el, row, text};

const VIEW_W: f32 = 960.0;
const VIEW_H: f32 = 540.0;
const FRAME_W: u32 = 1920;
const FRAME_H: u32 = 1080;
const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
const YELLOW: Color = Color { r: 0.96, g: 0.80, b: 0.22, a: 1.0 };
const YELLOW_FILL: Color = Color { r: 0.96, g: 0.80, b: 0.22, a: 0.30 };

static FRAMES_PUSHED: AtomicU64 = AtomicU64::new(0);
static PUSH_NANOS: AtomicU64 = AtomicU64::new(0);

struct State {
    frame: Pixels,
    /// start, bend control, end — in viewport points.
    arrow: [[f32; 2]; 3],
    grabbed: Option<usize>,
    http_hits: u32,
}

fn init() -> State {
    State {
        frame: Pixels::new(),
        arrow: [[380.0, 300.0], [470.0, 200.0], [600.0, 250.0]],
        grabbed: None,
        http_hits: 0,
    }
}

fn quad(p: [[f32; 2]; 3], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    [
        u * u * p[0][0] + 2.0 * u * t * p[1][0] + t * t * p[2][0],
        u * u * p[0][1] + 2.0 * u * t * p[1][1] + t * t * p[2][1],
    ]
}

fn overlay(s: &State) -> Shape {
    let a = s.arrow;
    // Player ellipse at the arrow's start (flattened, as if lying on the grass).
    let ring: Vec<[f32; 2]> = (0..48)
        .map(|i| {
            let t = i as f32 / 48.0 * std::f32::consts::TAU;
            [a[0][0] + 34.0 * t.cos(), a[0][1] + 11.0 * t.sin()]
        })
        .collect();
    // Dashed curve, stopping short of the head.
    let curve: Vec<[f32; 2]> = (0..=64).map(|i| quad(a, i as f32 / 64.0 * 0.94)).collect();
    // Arrowhead along the end tangent.
    let tip = a[2];
    let back = quad(a, 0.94);
    let (dx, dy) = (tip[0] - back[0], tip[1] - back[1]);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let base = [tip[0] - ux * 18.0, tip[1] - uy * 18.0];
    let head = vec![tip, [base[0] - uy * 9.0, base[1] + ux * 9.0], [base[0] + uy * 9.0, base[1] - ux * 9.0]];

    let mut shape = Shape::new()
        .fill(ring.clone(), YELLOW_FILL)
        .stroke_styled(ring, true, 2.5, StrokeStyle::default(), YELLOW)
        .stroke_styled(curve, false, 4.0, StrokeStyle::default().with_dash_array([14.0, 9.0]), WHITE)
        .fill(head, WHITE);
    for p in a {
        shape = shape.line(p, p, 10.0, LineCap::Round, Color { a: 0.6, ..WHITE });
    }
    shape
}

fn on_drag(s: &mut State, d: &rune::Drag) {
    match d.phase {
        Phase::Down => {
            s.grabbed = s
                .arrow
                .iter()
                .enumerate()
                .map(|(i, p)| (i, (p[0] - d.x).powi(2) + (p[1] - d.y).powi(2)))
                .filter(|(_, d2)| *d2 < 24.0 * 24.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
        }
        Phase::Move => {
            if let Some(i) = s.grabbed {
                s.arrow[i] = [d.x.clamp(0.0, VIEW_W), d.y.clamp(0.0, VIEW_H)];
            }
        }
        Phase::Up => s.grabbed = None,
    }
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let pushed = FRAMES_PUSHED.load(Ordering::Relaxed);
    let avg_push_ms = PUSH_NANOS.load(Ordering::Relaxed) as f64 / pushed.max(1) as f64 / 1e6;
    let stage = el()
        .key("viewport")
        .size(VIEW_W, VIEW_H)
        .child(el().size(VIEW_W, VIEW_H).absolute(0.0, 0.0).pixels_fit(&s.frame, rune::SurfaceFit::Fill))
        .child(
            canvas(overlay(s))
                .key("overlay")
                .size(VIEW_W, VIEW_H)
                .absolute(0.0, 0.0)
                .on_drag(|s: &mut State, d, _| on_drag(s, d)),
        );
    let status = row().gap(16.0).child(text(format!(
        "frames pushed {pushed} · avg push {avg_push_ms:.2} ms · http hits {} · drag the dots",
        s.http_hits
    )));
    col().key("root").padding(12.0).gap(8.0).fill(Color { r: 0.1, g: 0.1, b: 0.11, a: 1.0 }).child(stage).child(status)
}

fn load_frame(path: Option<&str>) -> Vec<u8> {
    if let Some(p) = path {
        if let Ok(img) = image::open(p) {
            let img = img.resize_exact(FRAME_W, FRAME_H, image::imageops::FilterType::Triangle);
            return img.to_rgba8().into_raw();
        }
        eprintln!("could not open {p}, using a synthetic pitch");
    }
    let mut buf = vec![0u8; (FRAME_W * FRAME_H * 4) as usize];
    for (i, px) in buf.chunks_exact_mut(4).enumerate() {
        let stripe = ((i as u32 % FRAME_W) / 120) % 2 == 0;
        px.copy_from_slice(if stripe { &[46, 125, 50, 255] } else { &[56, 142, 60, 255] });
    }
    buf
}

fn spawn_producer(pixels: Pixels, base: Vec<u8>) {
    std::thread::spawn(move || {
        let period = Duration::from_millis(20); // 50 fps
        let mut next = Instant::now();
        for n in 0u64.. {
            let t = Instant::now();
            let mut frame = base.clone();
            let bar_x = (n * 12 % FRAME_W as u64) as usize;
            for y in 0..FRAME_H as usize {
                for x in bar_x..(bar_x + 8).min(FRAME_W as usize) {
                    let o = (y * FRAME_W as usize + x) * 4;
                    frame[o..o + 3].copy_from_slice(&[255, 64, 64]);
                }
            }
            pixels.set_shared(FRAME_W, FRAME_H, Arc::from(frame));
            PUSH_NANOS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
            FRAMES_PUSHED.fetch_add(1, Ordering::Relaxed);
            next += period;
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    });
}

fn spawn_http(handle: rune::AppHandle<State>) {
    std::thread::spawn(move || {
        let Ok(server) = tiny_http::Server::http("127.0.0.1:7878") else {
            eprintln!("http: port 7878 busy, endpoint disabled");
            return;
        };
        for req in server.incoming_requests() {
            let nums: Vec<f32> = req.url().trim_start_matches("/arrow/").split('/').filter_map(|v| v.parse().ok()).collect();
            let reply = if req.url().starts_with("/arrow/") && nums.len() == 6 {
                handle.update(move |s: &mut State, _| {
                    s.arrow = [[nums[0], nums[1]], [nums[2], nums[3]], [nums[4], nums[5]]];
                    s.http_hits += 1;
                });
                "ok\n"
            } else {
                "usage: /arrow/x1/y1/cx/cy/x2/y2\n"
            };
            let _ = req.respond(tiny_http::Response::from_string(reply));
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| a.starts_with("--snap") || a == "--tree" || a == "--script");
    let frame_path = args.iter().skip(1).find(|a| !a.starts_with("--") && a.ends_with(".png") && !headless);
    let base = load_frame(frame_path.map(String::as_str));

    let app = rune::App::new(AppSpec::new("football-notes viewport PoC", (VIEW_W + 24.0, VIEW_H + 60.0), init, view));
    let handle = app.handle();
    // The producer needs the state's Pixels handle; take it once the app is running.
    handle.update(move |s: &mut State, _| {
        s.frame.set(FRAME_W, FRAME_H, base.clone());
        if !headless {
            spawn_producer(s.frame.clone(), base);
        }
    });
    if !headless {
        spawn_http(handle);
    }
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn dragging_the_end_handle_moves_the_arrow_tip() {
        let mut rt = Runtime::new(init(), view, (VIEW_W + 24.0, VIEW_H + 60.0), Env { system_dark: true, scale: 2.0 });
        rt.frame(0.0);
        let (ox, oy) = rt.find("overlay").unwrap();
        // find() gives the element centre; convert the end handle to window coordinates.
        let (left, top) = (ox - VIEW_W / 2.0, oy - VIEW_H / 2.0);
        let end = rt.state.arrow[2];
        rt.pointer_down(left + end[0], top + end[1]);
        rt.pointer_move(left + end[0] + 40.0, top + end[1] + 30.0);
        rt.pointer_up(left + end[0] + 40.0, top + end[1] + 30.0);
        rt.frame(0.0);
        let moved = rt.state.arrow[2];
        assert!((moved[0] - (end[0] + 40.0)).abs() < 1.0 && (moved[1] - (end[1] + 30.0)).abs() < 1.0, "{moved:?}");
    }
}
