//! Match data: TheAnalyst/Opta files and pasted line-ups, turned into `core::fixture::Match`.

pub mod roster;
pub mod theanalyst;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("reading {0}: {1}")]
    Io(String, std::io::Error),
    #[error("{0} is not valid JSON: {1}")]
    Json(String, serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}
