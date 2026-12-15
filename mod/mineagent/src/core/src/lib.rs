//! MineAgent's brain for Horizon: world model, Baritone-class navigation, combat, survival
//! reflexes, inventory planning, trusted chat, goals/jobs/watches and the tool surface.
//! Pure Rust with no dependencies, so the native mod links it as a local crate and the MCP
//! server and the tests use it directly.

pub mod blocks;
pub mod discovery;
pub mod geom;
pub mod inventory;
pub mod json;
pub mod path;
pub mod sim;
pub mod snapshot;

pub use json::Json;
