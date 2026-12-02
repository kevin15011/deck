//! Explicit Deck 1 migration. The caller supplies the source roots after plan
//! acceptance. No serve path discovers legacy storage or takes a legacy lock.
mod cleanup;
pub(crate) mod fs;
pub(crate) mod http;
mod import;
mod journal;
mod preview;
mod runners;
#[cfg(test)]
mod tests;

pub use import::{NativeCodex, Sources, import_deck1, verify_import};
pub use journal::{Continuation, Item, Job};

pub(crate) use journal::purge_session_items;
