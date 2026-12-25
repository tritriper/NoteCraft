//! The engine's built-in commands.

pub(crate) mod attachment;
pub(crate) mod block;
pub(crate) mod clipboard;
pub(crate) mod conflict;
pub(crate) mod duplicate;
pub(crate) mod edit;
pub(crate) mod link;
pub(crate) mod page;
mod page_blocks;
pub(crate) mod search;
pub(crate) mod section;
pub(crate) mod table;
pub(crate) mod tree;
pub(crate) mod workspace;

pub(crate) use page::{PAGE_FILE_MAX, TITLE_MAX};
