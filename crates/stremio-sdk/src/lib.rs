//! Author a Stremio add-on and query it directly or over HTTP.
//!
//! Implement [`Addon`] and call [`query()`] with a [`Query`]. The optional
//! `server` feature provides an Axum router. The optional `client` feature
//! provides a client for installed HTTP add-ons.

mod addon;
mod model;
mod query;

#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "server")]
pub mod server;

pub use addon::{Addon, HandlerError, HandlerResult, Reply, query};
pub use model::*;
pub use query::{PathError, Query, Request, Resource};
