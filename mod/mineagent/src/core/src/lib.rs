//! MineAgent's brain for Horizon: world model, Baritone-class navigation, combat, survival
//! reflexes, inventory planning, trusted chat, goals/jobs/watches and the tool surface.
//! Pure Rust with no dependencies, so the native mod links it as a local crate and the MCP
//! server and the tests use it directly.

pub mod agent;
pub mod blocks;
pub mod boat;
pub mod brain;
pub mod chat;
pub mod clear_area;
pub mod combat;
pub mod discovery;
pub mod fleet_policy;
pub mod geom;
pub mod interact;
pub mod workshop;
pub mod inventory;
pub mod json;
pub mod path;
pub mod reflex;
pub mod sim;
pub mod speedcast;
mod barter;
mod bastion;
mod gold;
mod gravel;
mod fieldcraft;
pub mod speedrun;
pub mod snapshot;
pub mod blackbox;
mod build_commit;

pub use json::Json;

pub mod progression;
pub mod flight;
pub mod observations;
pub mod expedition;
pub mod utility;
pub mod builder;
pub mod endgame;
pub mod portal;
pub mod shelter;
pub mod forage;
