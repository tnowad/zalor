//! [`State`]'s handling of whole conversations: list actions, stars, notices and timers.

#[cfg(test)]
mod busy_tests;
#[cfg(test)]
mod hidden_tests;
pub(super) mod list_actions;
mod notices;
#[cfg(test)]
mod notices_tests;
mod outbox;
mod row_extras;
#[cfg(test)]
mod row_extras_tests;
mod segments;
mod starred;
#[cfg(test)]
mod starred_tests;
mod vanish;
#[cfg(test)]
mod vanish_tests;

use super::State;
