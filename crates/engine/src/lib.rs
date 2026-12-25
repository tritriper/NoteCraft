//! NoteCraft engine (layer L4): the editing session, undo and redo, the command registry
//! (every user action is a `CommandSpec` with a stable id) and the parity catalog. The UI, the CLI
//! and the MCP server all go through it.
//!
//! A command is declared once as data (id, label, parameters schema, handler). `Session::run`
//! validates the parameters, calls the handler with a `Ctx` that stages file changes, commits
//! them (rolling back on failure) and records one undo step. See ADR 0003. The `workspace.*`
//! commands open, create and close the session's workspace on disk (ADR 0005).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod address;
mod adopted;
mod b64;
mod blocks;
pub mod catalog;
mod commands;
mod conflicts;
mod ctx;
mod error;
mod feed;
mod files;
mod history;
mod journal;
mod linkpath;
mod lock;
mod mentions;
mod pages;
mod picture;
mod registry;
mod rescan;
mod roots;
mod sample;
mod schema;
mod search;
mod session;
mod watch;
mod workspace;

pub use address::{Address, address};
pub use adopted::adopted_id;
pub use blocks::{Selection, cluster_end, cluster_start};
pub use commands::link::LinkTarget;
pub use ctx::Ctx;
pub use error::{CmdError, CmdResult, ErrorCode};
pub use feed::{ChangeKind, ChangeRecord};
pub use files::{DirEntry, EntryKind, FileError, Files};
pub use history::{HistoryEntry, UNDO_LIMIT};
pub use lock::{LOCK_WAIT, Process};
pub use notecraft_search::fold;
pub use notecraft_store::{ACTOR_NAME_MAX, Actor, ActorKind};
pub use pages::front_matter_problem;
pub use picture::{Picture, Unreadable, is_picture, read_picture};
pub use registry::{CommandInfo, CommandSpec, Handler, Lifecycle, Registry};
pub use roots::Roots;
pub use schema::{Field, Kind, ParamsSchema};
pub use search::IndexStatus;
pub use session::Session;
pub use watch::{FolderWatch, MAX_WAIT_MS, QUIET_MS, WatchBatch, WatchStep, Watching};
