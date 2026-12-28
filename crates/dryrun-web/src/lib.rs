//! Authenticated localhost-only web server for `dryrun`.

pub mod assets;
pub mod auth;
pub mod server;

pub use auth::SessionToken;
pub use server::{WebState, bind_local, build_router, open_browser};
