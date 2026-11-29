//! Brisk core: Slack Web API + Socket Mode + local SQLite cache.
//! UI layers (Tauri) talk only to this crate.
pub mod api;
pub mod cache;
pub mod error;
pub mod socket;
pub mod types;
