//! MCP stdio server exposing shadow workspace tools for `dryrun`.

pub mod roots;
pub mod server;
pub mod untrusted;

pub use roots::ApprovedRoots;
pub use server::DryrunMcpServer;
