//! Acceptance tests of US-L0-02 (session, undo/redo, command registry), US-L0-03 (workspace) US-L0-10 (transactions) and US-L0-11 (workspace lock): one integration binary.

mod actor;
mod adopt;
mod batch;
mod batch_lock;
mod catalog;
mod crash;
mod failures;
mod gate_2_1;
mod gate_2_3;
mod hostile;
mod lock;
mod pages;
mod pages_crash;
mod pages_review;
mod params;
mod registry;
mod roundtrip;
mod search;
mod source_mode;
mod support;
mod text_blocks;
mod transactions;
mod tree;
mod undo;
mod workspace;
mod workspace_gate12;
