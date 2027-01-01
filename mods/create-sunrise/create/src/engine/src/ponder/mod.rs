//! Ponder 1.0.82's scenes (MIT, Creators of Create): a small world, a schedule of instructions
//! over it and what they show, kept apart from the game so each rule is tested here.

pub mod anim;
pub mod builder;
pub mod effects;
pub mod fluid;
pub mod geom;
pub mod gui;
pub mod layout;
pub mod live;
pub mod machines;
pub mod outline;
pub mod plumbing;
pub mod registry;
pub mod scene;
pub mod scenes;
pub mod session;
pub mod world;

#[cfg(test)]
mod tests;
