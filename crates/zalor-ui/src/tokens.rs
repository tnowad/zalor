//! Design tokens: the sizes screens and [`crate::components`] use instead of literals. The values
//! are the ones most common in the code when they were collected, so moving a screen to them
//! changes little. Colours live in [`crate::theme::Palette`].

#![allow(dead_code, reason = "screens move to the tokens one by one")]

/// Font sizes. Pair them with [`crate::theme::regular`] or [`crate::theme::semibold`].
pub mod text {
    /// Unread counts.
    pub const BADGE: f32 = 11.0;
    /// Timestamps, footnotes.
    pub const CAPTION: f32 = 12.0;
    /// Secondary lines, button labels, compact fields.
    pub const SMALL: f32 = 13.0;
    /// Body text.
    pub const BODY: f32 = 14.0;
    /// Card and section titles.
    pub const SUBTITLE: f32 = 15.0;
    /// Modal titles and list names.
    pub const TITLE: f32 = 16.0;
    /// Page headings.
    pub const HEADLINE: f32 = 18.0;
}

/// Gaps and padding.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 6.0;
    pub const M: f32 = 8.0;
    pub const L: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const XXL: f32 = 24.0;
}

/// Corner radii.
pub mod radius {
    /// Buttons, outlined fields.
    pub const SMALL: u8 = 4;
    /// Hover fills, filled fields, settings cards.
    pub const CONTROL: u8 = 6;
    /// Modals, page cards, chat rows, badges.
    pub const CARD: u8 = 8;
}

/// Control, row and icon sizes with a mouse. Touch mode enlarges targets with
/// [`crate::input_mode::target`].
pub mod size {
    /// The smallest target under a finger.
    pub const TOUCH_TARGET: f32 = 44.0;
    /// Fields, icon buttons.
    pub const CONTROL: f32 = 32.0;
    /// Text buttons.
    pub const BUTTON: f32 = 30.0;
    pub const BUTTON_MIN_WIDTH: f32 = 88.0;
    /// Modal title bar.
    pub const HEADER: f32 = 48.0;
    /// A one-line row.
    pub const ROW: f32 = 48.0;
    /// Avatar, name, second line, buttons.
    pub const ROW_TWO_LINE: f32 = 72.0;
    /// The chat list's row.
    pub const ROW_CHAT: f32 = 78.0;
    /// A tab strip.
    pub const TABS: f32 = 34.0;
    pub const AVATAR: f32 = 48.0;
    pub const AVATAR_SMALL: f32 = 40.0;
    pub const ICON_SMALL: f32 = 14.0;
    pub const ICON: f32 = 18.0;
    pub const ICON_LARGE: f32 = 24.0;
    /// The picture of an empty state.
    pub const ICON_EMPTY: f32 = 56.0;
}

/// Colours drawn over pictures and video. They are the same in both themes.
pub mod overlay {
    use egui::Color32;

    /// Text and icons.
    pub const FG: Color32 = Color32::WHITE;
    // White at alpha 170, premultiplied; the other two likewise.
    pub const FG_DIM: Color32 = Color32::from_rgba_premultiplied(170, 170, 170, 170);
    /// Behind a control sitting on a picture.
    pub const CONTROL_BG: Color32 = Color32::from_black_alpha(90);
    /// Added under a hovered control.
    pub const HOVER: Color32 = Color32::from_rgba_premultiplied(40, 40, 40, 40);
    /// An unfilled progress track.
    pub const TRACK: Color32 = Color32::from_rgba_premultiplied(60, 60, 60, 60);
    /// Behind a full-screen viewer's chrome.
    pub const BACKDROP: Color32 = Color32::from_black_alpha(190);
}
