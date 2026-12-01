//! The api crate's one integration binary: the HTTP client against a scripted local server, the
//! updater's helpers, and an opt-in check against the real API.

mod client;
mod live;
mod server;
mod updates;
