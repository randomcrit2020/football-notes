//! Detected people and the ball, their masks, and team assignment.

use serde::{Deserialize, Serialize};

use crate::annotation::P2;
use crate::style::Color;

/// A binary mask inside a box of the frame, stored as run lengths so project files stay small.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Mask {
    /// Top-left corner and size of the box, in frame pixels.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Alternating run lengths in row-major order, starting with an "off" run (which may be 0).
    pub rle: Vec<u32>,
}

impl Mask {
    /// From a row-major bitmap of size `w`×`h` placed at (`x`, `y`).
    pub fn from_bitmap(x: u32, y: u32, w: u32, h: u32, on: &[bool]) -> Mask {
        let mut rle = Vec::new();
        let mut state = false;
        let mut run = 0u32;
        for &b in on {
            if b != state {
                rle.push(run);
                run = 0;
                state = b;
            }
            run += 1;
        }
        rle.push(run);
        Mask { x, y, w, h, rle }
    }

    pub fn to_bitmap(&self) -> Vec<bool> {
        let mut out = Vec::with_capacity((self.w * self.h) as usize);
        for (i, &run) in self.rle.iter().enumerate() {
            out.extend(std::iter::repeat_n(i % 2 == 1, run as usize));
        }
        out.resize((self.w * self.h) as usize, false);
        out
    }

    pub fn area(&self) -> u64 {
        self.rle.iter().skip(1).step_by(2).map(|&r| r as u64).sum()
    }

    /// Calls `f(x, y)` for every pixel of the mask that is on, in frame coordinates.
    pub fn for_each_on(&self, mut f: impl FnMut(u32, u32)) {
        let mut i = 0u32;
        for (k, &run) in self.rle.iter().enumerate() {
            if k % 2 == 1 {
                for j in i..i + run {
                    if self.w > 0 {
                        f(self.x + j % self.w, self.y + j / self.w);
                    }
                }
            }
            i += run;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    #[default]
    Person,
    Ball,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Not yet decided (or not a person).
    #[default]
    Unknown,
    Outfield,
    Goalkeeper,
    Referee,
    /// Someone else on the pitch (staff, ball boy) or a person colour could not place.
    Other,
}

/// One detected person or ball in the frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Detection {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub class: Class,
    #[serde(default)]
    pub score: f32,
    /// x0, y0, x1, y1 in frame pixels.
    pub bbox: [f64; 4],
    /// Where the person touches the grass (bottom centre), frame pixels.
    pub foot: P2,
    /// The foot point on the pitch in metres, when the frame is calibrated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<P2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    /// Team id (see `Document::teams`), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default)]
    pub role: Role,
    /// Set by a manual override: automatic team assignment leaves this detection alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// How clearly the shirt colour matched its team (ΔE to the runner-up minus ΔE to the
    /// winner). Small values deserve a look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f32>,
    /// The shirt colour that was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shirt: Option<Color>,
    /// Who this is: a player id from the match line-ups (`Document::fixture`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roster_id: Option<String>,
}

/// A team (or the referees) and its kit colours, first colour = shirt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Team {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kit: Vec<Color>,
    /// Goalkeeper shirt colours, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goalkeeper: Vec<Color>,
    /// The kit colour was measured from the frame (not given by match data or by hand), so a
    /// new detection run measures it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measured: bool,
}

/// Which pixels hide `under_players` drawings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Occlusion {
    /// Player masks where detections exist, plus the grass key for everything else.
    #[default]
    Auto,
    /// Only the detected players' masks.
    Players,
    /// Only the grass key.
    GrassKey,
    /// Nothing: `under_players` drawings go over everything.
    None,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_round_trip() {
        let bits: Vec<bool> = (0..35).map(|i| (i * 7 % 5) < 2).collect();
        let m = Mask::from_bitmap(10, 20, 7, 5, &bits);
        assert_eq!(m.to_bitmap(), bits);
        assert_eq!(m.area(), bits.iter().filter(|b| **b).count() as u64);
        let mut seen = Vec::new();
        m.for_each_on(|x, y| seen.push((x, y)));
        assert_eq!(seen.len() as u64, m.area());
        assert!(seen.iter().all(|&(x, y)| (10..17).contains(&x) && (20..25).contains(&y)));
    }

    #[test]
    fn mask_starting_on() {
        let m = Mask::from_bitmap(0, 0, 2, 2, &[true, true, false, true]);
        assert_eq!(m.rle, vec![0, 2, 1, 1]);
    }
}
