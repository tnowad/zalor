//! Headless tests that drive whole screens. A module's own tests stay beside it.

#[cfg(test)]
mod a11y_tests;
#[cfg(test)]
mod call_tools_tests;
#[cfg(test)]
pub(crate) mod component_gallery;
#[cfg(test)]
pub(crate) mod dialog_size_tests;
#[cfg(test)]
mod guide_tests;
#[cfg(test)]
pub(crate) mod hidden_filter_tests;
#[cfg(test)]
pub(crate) mod hostile_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(test)]
pub(crate) mod leftover_size_tests;
#[cfg(test)]
pub(crate) mod media_touch_tests;
#[cfg(test)]
#[cfg(test)]
pub(crate) mod menu_check;
#[cfg(test)]
pub(crate) mod painted_checks;
pub(crate) mod perf_tests;
#[cfg(test)]
pub(crate) mod privacy_ui_tests;
#[cfg(test)]
pub(crate) mod responsive_tests;
#[cfg(test)]
mod scale_tests;
pub(crate) mod screen_list;
#[cfg(test)]
pub(crate) mod screen_size_tests;
#[cfg(test)]
pub(crate) mod signin_message_tests;
mod slow_tests;
#[cfg(test)]
pub(crate) mod snapshot_tests;
#[cfg(test)]
pub(crate) mod support;
#[cfg(test)]
mod touch_flows;
#[cfg(test)]
pub(crate) mod transfer_tests;
#[cfg(test)]
pub(crate) mod video_player_tests;
#[cfg(test)]
pub(crate) mod video_tests;
#[cfg(test)]
mod words_tests;
