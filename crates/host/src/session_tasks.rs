//! Original logical member ownership over the Rust task store. Native children
//! have independent process ownership; a waiting Lead never occupies their slot.

mod admission;
mod command;
mod evidence;
mod execution;
mod ledger;
mod outcome;

pub use command::tool;
pub(crate) use command::{check_owner, tool_with_original};
pub(crate) use evidence::{handoff, member_result};
pub use execution::start;
pub(crate) use execution::{cancelled, update, validate_authority, validate_original_task};
pub use ledger::inspect_events;
pub(crate) use outcome::save_member_settlement;

#[cfg(test)]
mod tests;
