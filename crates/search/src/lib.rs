//! NoteCraft search (layer L3): the full-text index over a workspace's pages (SPEC §8, US-L1-10,
//! US-L1-20).
//!
//! The index is in memory and knows nothing of files: the caller gives it each item's title and
//! Markdown body under a key of its choice, and replaces or removes them as they change. It holds
//! no path to disk, so it can be rebuilt at any time.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod fold;
mod index;
mod plain;
mod query;

pub use fold::fold;
pub use index::{Doc, Hit, Index, Options, Outcome, Work};
pub use plain::plain_line;
pub use query::Query;
