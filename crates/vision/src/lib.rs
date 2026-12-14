//! Model inference: pitch calibration, player detection, masks and team colours.

pub mod calibrate;
pub mod players;
pub mod pnlcalib;
pub mod runtime;
pub mod shot;
pub mod teams;
pub mod track;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("model file not found: {0}")]
    ModelMissing(String),
    #[error("onnx runtime: {0}")]
    Runtime(String),
    #[error("unexpected model output: {0}")]
    Output(String),
}

pub type Result<T> = std::result::Result<T, Error>;
