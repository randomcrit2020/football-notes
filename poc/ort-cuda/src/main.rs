//! M0 gate: can ONNX Runtime run on this GPU from Rust, and how fast?
//!
//! Usage: cargo run --release -- <model.onnx> [cpu|directml|cuda ...]

use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use ort::environment::Environment;
use ort::ep::{self, ExecutionProviderDispatch};
use ort::session::Session;
use ort::value::Tensor;

const SHAPE: [usize; 4] = [1, 3, 540, 960];
const RUNS: u32 = 20;

/// ort's builder errors carry the builder back and are not Send, so anyhow can't take them.
fn ok<T, R>(r: std::result::Result<T, ort::Error<R>>) -> Result<T> {
    r.map_err(|e| anyhow!("{e}"))
}

fn provider(name: &str) -> Result<ExecutionProviderDispatch> {
    Ok(match name {
        "cpu" => ep::CPU::default().build(),
        "directml" => ep::DirectML::default().build().error_on_failure(),
        "cuda" => ep::CUDA::default().build().error_on_failure(),
        other => anyhow::bail!("unknown provider {other}"),
    })
}

fn bench(env: &Environment, model: &str, name: &str) -> Result<()> {
    let mut builder = ok(Session::builder(env))?;
    if name == "directml" {
        // DirectML requires sequential execution and no memory pattern.
        builder = ok(ok(builder.with_parallel_execution(false))?.with_memory_pattern(false))?;
    }
    let mut session = ok(ok(builder.with_execution_providers([provider(name)?]))?
        .commit_from_file(model))
    .with_context(|| format!("creating {name} session"))?;

    let data = vec![0.5f32; SHAPE.iter().product()];
    let mut times = Vec::new();
    for i in 0..=RUNS {
        let input = Tensor::from_array((SHAPE, data.clone()))?;
        let t = Instant::now();
        let out = session.run(ort::inputs!["input" => input])?;
        let (shape, _) = out["heatmaps"].try_extract_tensor::<f32>()?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if i == 0 {
            println!("{name:>8}: first run {ms:8.1} ms (warm-up), output {shape:?}");
        } else {
            times.push(ms);
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    println!(
        "{name:>8}: median {:6.1} ms, min {:6.1} ms over {RUNS} runs",
        times[times.len() / 2],
        times[0]
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let model = args.next().context("usage: poc-ort-cuda <model.onnx> [providers...]")?;
    let providers: Vec<String> = args.collect();
    let providers = if providers.is_empty() {
        vec!["cpu".into(), "directml".into(), "cuda".into()]
    } else {
        providers
    };
    let env = ok(ort::init().build())?;
    for p in &providers {
        if let Err(e) = bench(&env, &model, p) {
            println!("{p:>8}: FAILED: {e:#}");
        }
    }
    Ok(())
}
