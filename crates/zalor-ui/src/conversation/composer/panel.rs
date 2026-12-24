//! The popup behind the input's smiley and the toolbar's sticker button: one panel with the tabs
//! STICKER, EMOJI and GIF, as the official client has (the GIF tab is [`super::gifs`]). The tab is remembered in the emoji
//! [`Picker`]; the two buttons open the panel on their own tab.

use egui::Ui;
use zalor_model::{State, StickerInfo};

use super::Request;
use super::stickers::StickerPanel;
use crate::emoji_picker::{self, Picker, Tab};

/// What the user picked in the panel this frame.
#[derive(Debug, Default)]
pub(super) struct Picked {
    /// Text to insert: a Unicode emoji or one of Zalo's text codes (`:d`).
    pub emoji: Option<String>,
    pub sticker: Option<StickerInfo>,
    /// A GIF picked in the GIF tab.
    pub gif: Option<zalor_model::GifItem>,
    /// Stickers to load for the panel.
    pub requests: Vec<Request>,
}

/// Draws the panel: the header, then the body of the active tab.
pub(super) fn show(
    ui: &mut Ui,
    picker: &mut Picker,
    stickers: &mut StickerPanel,
    state: &State,
) -> Picked {
    let mut result = Picked::default();
    ui.set_width(emoji_picker::panel_width(ui.ctx()));
    let on_emoji = picker.tab == Tab::Emoji;
    emoji_picker::tabs(
        ui,
        &mut picker.tab,
        on_emoji.then_some(&mut picker.search_open),
    );
    if picker.tab != Tab::Gif {
        super::gifs::hidden(ui);
    }
    match picker.tab {
        Tab::Emoji => result.emoji = emoji_picker::picker(ui, picker),
        Tab::Sticker => {
            let (sticker, requests) = stickers.show(ui, state);
            result.sticker = sticker;
            result.requests = requests;
        }
        Tab::Gif => {
            let (gif, requests) = super::gifs::show(ui, state);
            result.gif = gif;
            result.requests = requests;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::spaced;

    #[test]
    fn zalo_codes_get_spaces_and_unicode_does_not() {
        assert_eq!(spaced("", 0, ":d"), ":d ");
        assert_eq!(spaced("hi", 2, ":d"), " :d ");
        assert_eq!(spaced("hi ", 3, ":d"), ":d ");
        assert_eq!(spaced("hi there", 3, ":d"), ":d ");
        assert_eq!(spaced("hi  there", 3, ":d"), ":d");
        assert_eq!(spaced("hi there", 2, "/-heart"), " /-heart");
        assert_eq!(spaced("hi", 2, "😀"), "😀");
    }
}
