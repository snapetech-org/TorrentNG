//! TorrentNG Desktop: a native, low-footprint client for `torrentngd`.
//!
//! Everything except `app`/`ui` is plain logic that is unit-tested without a
//! display; the egui layer is deliberately thin.

pub mod api;
pub mod app;
pub mod backend;
pub mod config;
pub mod editor;
pub mod fmt;
pub mod history;
pub mod locale;
pub mod model;
pub mod open;
pub mod practice;
pub mod profiles;
pub mod recovery;
pub mod rotation;
pub mod schedule;
pub mod sync;
pub mod theme;
mod tools;
pub mod ui;
pub mod view;
