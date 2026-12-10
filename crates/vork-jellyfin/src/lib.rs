//! The Jellyfin API, as vork-media serves it.
//!
//! - [`models`]: every schema of the API as a Rust type (serde, the API's own
//!   field names), generated from its OpenAPI description by `tools/gen.py`.
//! - [`operation`]: every operation (method, path, parameters) and
//!   [`operation::Router`], which finds the operation a request is for.
//!
//! Jellyfin matches paths and query parameter names without regard to case,
//! and clients rely on it (`/videos/…` and `/Videos/…`, `fields` and `Fields`),
//! so the router does too.

mod generated;
mod guid;
pub mod operation;

pub use generated::models;
pub use generated::operations::{API_VERSION, OPERATIONS};
pub use guid::Guid;
