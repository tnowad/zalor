//! [`State`]'s actions on single messages.

pub(super) mod jumps;
mod link;
pub(super) mod live_location;
pub(super) mod msg_actions;
#[cfg(test)]
mod msg_actions_tests;
pub(super) mod reaction_line;
mod recall;
mod translate;
mod urgency;

use super::{HISTORY_PAGE, State};
