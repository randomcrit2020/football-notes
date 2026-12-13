//! Data model, project file, command set, undo/redo and pitch geometry.
//!
//! Coordinate convention (canonical pitch frame): metres, origin at the centre spot,
//! `x` along the length towards the right-hand goal of the main camera view,
//! `y` across the pitch towards the far touchline, `z` up. Right-handed.

pub mod annotation;
pub mod camera;
pub mod colorspace;
pub mod command;
pub mod curve;
pub mod document;
pub mod fixture;
pub mod gallery;
pub mod homography;
pub mod lm;
pub mod pitch;
pub mod players;
pub mod style;

pub use annotation::{Annotation, Layer, Shape, Space};
pub use camera::Camera;
pub use command::{Command, CommandError, Response, Session};
pub use document::Document;
pub use homography::Homography;
pub use style::{Color, Style};
