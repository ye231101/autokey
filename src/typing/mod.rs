//! Everything related to producing keystrokes: the human typing model, the
//! keystroke backends and the background engine that ties them together.

#[cfg(test)]
mod editor_model;
pub mod engine;
pub mod keyboard;
pub mod layout;
pub mod planner;
pub mod profile;
pub mod rng;

pub use engine::{Engine, PauseReason, Phase, RunConfig, Status};
pub use keyboard::{KeyMode, KeyOptions, LineBreak};
pub use planner::{CodeEditor, PlanOptions, build_plan};
pub use profile::{PRESETS, TypingProfile, matching_preset};
pub use rng::Rng;
