//! Visual effects: OKLab gradients, glows, layered shadows, bevels, image tiles, skeletons,
//! motion, the lightbox and variable-font typography.
//!
//! Ported from the verified recipes of the `egui-visual-effects` skill
//! (`~/.claude/skills/egui-visual-effects`): every function takes its colours from
//! [`foundations::FxTokens`], which `theme::Tokens` builds, never from literals.

pub mod depth;
pub mod foundations;
pub mod gradients;
pub mod lightbox;
pub mod motion;
pub mod tiles;
pub mod typography;
