//! Tables Django created (kept under their names, plan §3.1) and the ones Rust adds.
pub mod config;
pub mod gateway;
pub mod session;
pub mod social_auth;
pub mod user;

pub use config::Entity as Config;
pub use gateway::Entity as Gateway;
pub use session::Entity as Session;
pub use social_auth::Entity as SocialAuth;
pub use user::Entity as User;
