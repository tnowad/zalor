//! Design tokens: the sizes screens and [`crate::components`] use instead of literals. The values
//! are the ones most common in the code when they were collected, so moving a screen to them
//! changes little. Colours live in [`crate::theme::Palette`].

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
    /// A name or heading set apart: a profile, the welcome page.
    pub const LARGE: f32 = 20.0;
    /// The title of a whole screen: sign-in, the lock screen.
    pub const DISPLAY: f32 = 24.0;
    /// The one big line of a screen: a caller's name, a count of seconds.
    pub const HERO: f32 = 28.0;
}

/// Gaps and padding.
pub mod space {
    /// A hairline gap: lines that belong to one another.
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const S: f32 = 6.0;
    pub const M: f32 = 8.0;
    pub const L: f32 = 12.0;
    pub const XL: f32 = 16.0;
    /// Around the content of a page or sheet.
    pub const PAGE: f32 = 20.0;
    pub const XXL: f32 = 24.0;
}

/// [`space`] as margins take it.
pub mod pad {
    pub const XXS: i8 = 2;
    pub const XS: i8 = 4;
    pub const S: i8 = 6;
    pub const M: i8 = 8;
    pub const L: i8 = 12;
    pub const XL: i8 = 16;
    pub const XXL: i8 = 24;
}

/// Corner radii.
pub mod radius {
    /// Bars and other thin marks.
    pub const HAIR: u8 = 2;
    /// Buttons, outlined fields.
    pub const SMALL: u8 = 4;
    /// Hover fills, filled fields, settings cards.
    pub const CONTROL: u8 = 6;
    /// Modals, page cards, chat rows, badges.
    pub const CARD: u8 = 8;
    /// Panels that float: sheets, popovers, large tiles.
    pub const LARGE: u8 = 12;
    /// Pills: chips and round-ended buttons.
    pub const PILL: u8 = 16;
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

/// Fills of call and status controls. They carry [`overlay::FG`] text in both themes, so each is
/// dark enough for 4.5:1 against white.
pub mod status {
    use egui::Color32;

    /// Answer, join, call again.
    pub const ACCEPT: Color32 = Color32::from_rgb(0x15, 0x80, 0x3d);
    /// Decline, hang up, stop.
    pub const DECLINE: Color32 = Color32::from_rgb(0xdc, 0x26, 0x26);
    /// Something of yours is going out: screen sharing.
    pub const CAUTION: Color32 = Color32::from_rgb(0xb4, 0x53, 0x09);
    /// A third choice beside answering and declining.
    pub const NEUTRAL: Color32 = Color32::from_rgb(0x47, 0x55, 0x69);
}

/// Colours drawn over pictures and video. They are the same in both themes.
pub mod overlay {
    use egui::Color32;

    /// Text and icons.
    pub const FG: Color32 = Color32::WHITE;
    /// The tint that leaves a painted picture as it is.
    pub const UNTINTED: Color32 = Color32::WHITE;
    /// The bubble counting reactions, and the dots flashing around it, as in Zalo for Android.
    pub const COUNTER: Color32 = Color32::from_rgb(251, 183, 26);
    pub const FLASH_OUTER: Color32 = Color32::from_rgb(80, 227, 194);
    pub const FLASH_INNER: Color32 = Color32::from_rgb(242, 99, 99);
    /// Secondary text on a dark stage or backdrop.
    pub const FG_DIM: Color32 = Color32::from_gray(200);
    /// The background of the call stage and of a tile waiting for video.
    pub const STAGE: Color32 = Color32::from_gray(18);
    pub const TILE: Color32 = Color32::from_gray(40);
    /// A menu over a picture.
    pub const MENU: Color32 = Color32::from_rgb(38, 40, 44);
    /// Behind a control sitting on a picture.
    pub const CONTROL_BG: Color32 = Color32::from_black_alpha(90);
    /// The soft edge under a card.
    pub const HAIRLINE: Color32 = Color32::from_black_alpha(15);
    /// Behind a label or a play button on a picture.
    pub const SHADE: Color32 = Color32::from_black_alpha(140);
    /// The same where the picture is busy.
    pub const SHADE_STRONG: Color32 = Color32::from_black_alpha(190);
    /// Behind a picture shown on its own.
    pub const BACKDROP: Color32 = Color32::from_black_alpha(235);
    /// Lighter fills over dark or coloured ground: resting, set apart, hovered.
    pub const FILL: Color32 = Color32::from_rgba_premultiplied(28, 28, 28, 28);
    pub const FILL_STRONG: Color32 = Color32::from_rgba_premultiplied(40, 40, 40, 40);
    pub const FILL_HOVER: Color32 = Color32::from_rgba_premultiplied(60, 60, 60, 60);
    /// An outline that must show over video.
    pub const OUTLINE: Color32 = Color32::from_rgba_premultiplied(120, 120, 120, 120);
}
