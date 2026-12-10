//! The HTTP service: Django's routes and middleware rebuilt on axum (plan §3).
pub mod api;
pub mod auth;
pub mod cli;
pub mod cookies;
pub mod csrf;
pub mod error;
pub mod router;
pub mod security;
pub mod serve;
pub mod session;
pub mod state;
pub mod ui;
pub mod web;

pub use router::build as build_router;
pub use state::AppState;
