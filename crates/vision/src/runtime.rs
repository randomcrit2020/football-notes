//! ONNX Runtime setup: execution provider selection (CUDA, then DirectML, then CPU).

use std::path::{Path, PathBuf};

use ort::environment::Environment;
use ort::ep;
use ort::session::Session;

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Provider {
    Cuda,
    DirectMl,
    Cpu,
}

fn ort_err<R>(e: ort::Error<R>) -> Error {
    Error::Runtime(e.to_string())
}

/// Directories holding NVIDIA's CUDA 13 / cuDNN 9 DLLs installed into `.cuda/` by uv
/// (see docs/dev-setup.md), searched upwards from `start`.
pub fn local_cuda_dirs(start: &Path) -> Vec<PathBuf> {
    for dir in start.ancestors() {
        let base = dir.join(".cuda").join("nvidia");
        let found: Vec<PathBuf> = [base.join("cu13").join("bin").join("x86_64"), base.join("cudnn").join("bin")]
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

/// Prepends the local CUDA DLL folders to this process's PATH so ONNX Runtime's CUDA provider
/// can load them.
///
/// # Safety
/// Modifies the process environment: call at startup, before other threads exist.
pub unsafe fn add_local_cuda_to_path(start: &Path) -> Vec<PathBuf> {
    let dirs = local_cuda_dirs(start);
    if !dirs.is_empty() {
        let mut parts: Vec<PathBuf> = dirs.clone();
        if let Some(old) = std::env::var_os("PATH") {
            parts.extend(std::env::split_paths(&old));
        }
        if let Ok(joined) = std::env::join_paths(parts) {
            // SAFETY: the caller guarantees no other threads are running.
            unsafe { std::env::set_var("PATH", joined) };
        }
    }
    dirs
}

/// Shared ONNX Runtime environment.
pub struct Runtime {
    env: Environment,
}

impl Runtime {
    pub fn new() -> Result<Runtime> {
        Ok(Runtime { env: ort::init().with_name("football-notes").build().map_err(ort_err)? })
    }

    /// Loads a model on the first provider that works, in `order`.
    pub fn session(&self, model: &Path, order: &[Provider]) -> Result<(Session, Provider)> {
        if !model.is_file() {
            return Err(Error::ModelMissing(model.display().to_string()));
        }
        let mut last = None;
        for &p in order {
            match self.try_session(model, p) {
                Ok(s) => return Ok((s, p)),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| Error::Runtime("no execution provider given".into())))
    }

    fn try_session(&self, model: &Path, provider: Provider) -> Result<Session> {
        let mut b = Session::builder(&self.env).map_err(ort_err)?;
        let dispatch = match provider {
            Provider::Cuda => ep::CUDA::default().build().error_on_failure(),
            Provider::DirectMl => {
                b = b.with_parallel_execution(false).map_err(ort_err)?.with_memory_pattern(false).map_err(ort_err)?;
                ep::DirectML::default().build().error_on_failure()
            }
            Provider::Cpu => ep::CPU::default().build(),
        };
        b.with_execution_providers([dispatch]).map_err(ort_err)?.commit_from_file(model).map_err(ort_err)
    }
}

/// The default provider order for this platform.
pub fn default_providers() -> &'static [Provider] {
    if cfg!(windows) { &[Provider::Cuda, Provider::DirectMl, Provider::Cpu] } else { &[Provider::Cuda, Provider::Cpu] }
}
