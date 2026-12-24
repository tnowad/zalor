//! Shared building blocks of the screens; docs/ui-components.md says which to use when.
//! Sizes come from [`crate::tokens`], colours from [`crate::theme::Palette`], and every
//! interactive one grows to a 44 pt target in touch mode ([`crate::input_mode`]).

#![allow(dead_code, reason = "screens move to the components one by one")]

pub mod badge;
pub mod button;
pub mod dialog;
pub mod empty_state;
pub mod icon_button;
pub mod list_row;
pub mod loading;
pub mod section;
pub mod switch;
pub mod tabs;
pub mod text_field;
pub mod toast;

#[cfg(test)]
mod tests;
