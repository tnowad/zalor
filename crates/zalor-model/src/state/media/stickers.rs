//! Favourite stickers, the sticker store and the pack list's changes.
//!
//! GIF-tab intents on [`State`] (`crate::gif`): the lists the panel shows and sending one.

use super::State;
use crate::compose::StickerInfo;
use crate::domain::{Attachment, AttachmentKind, MessageBody};
use crate::event::Command;
use crate::gif::{GifCommand, GifItem, Gifs};
use crate::ids::{ConvId, Timestamp};
use crate::sticker::PackEdit;

impl State {
    /// Adds `sticker` to the favourites or takes it out.
    pub fn set_favorite_sticker(&mut self, sticker: &StickerInfo, on: bool) -> Option<Command> {
        self.account()?;
        let list = self.composer.set_favorite(sticker, on)?;
        self.mark_changed();
        Some(Command::SetFavoriteStickers(list))
    }

    /// Asks for the store's packs unless they are loaded or on their way.
    pub fn request_sticker_store(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_store()
    }

    /// Reads what is kept on this device (own stickers, GIF favourites...), once per account.
    pub fn request_my_stickers(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_my_stickers()
    }

    pub fn edit_my_stickers(&self, edit: crate::my_stickers::MyStickersEdit) -> Option<Command> {
        self.account()?;
        Some(Command::MyStickers(
            crate::my_stickers::MyStickersCommand::Edit(Box::new(edit)),
        ))
    }

    pub fn edit_sticker_packs(&self, edit: PackEdit) -> Option<Command> {
        self.account()?;
        Some(Command::EditStickerPacks(edit))
    }
}

impl State {
    /// The GIF tab's lists.
    pub fn gifs(&self) -> &Gifs {
        &self.gifs
    }

    /// The first page of trending GIFs, asked for once (the tab is open).
    pub fn request_gif_trending(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.request_trending().map(Command::Gif)
    }

    /// The next page of trending GIFs (the grid scrolled to its end).
    pub fn more_gif_trending(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.more_trending().map(Command::Gif)
    }

    /// The search box now holds `text`: shows its results (a text under two characters shows
    /// trending again).
    pub fn search_gifs(&mut self, text: &str) -> Option<Command> {
        self.account()?;
        self.gifs.search_for(text).map(Command::Gif)
    }

    /// The next page of the search results.
    pub fn more_gif_results(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.more_search().map(Command::Gif)
    }

    /// The GIF tab was opened: lists that failed may be asked for again.
    pub fn gif_tab_opened(&mut self) {
        self.gifs.reopened();
    }

    /// Sends `gif` (shown right away as a pending GIF message). PC `_sendGif`.
    pub fn send_gif(&mut self, conv: &ConvId, gif: GifItem, now: Timestamp) -> Option<Command> {
        let body = MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Gif {
                width: gif.width,
                height: gif.height,
            },
            url: Some(gif.original_url.clone()).filter(|u| !u.is_empty()),
            thumb_url: Some(gif.normal_url.clone()).filter(|u| !u.is_empty()),
            ..Attachment::default()
        });
        let local_id = self.insert_pending(conv, body, now)?;
        self.gifs.remember_sent(local_id, gif.clone());
        Some(Command::Gif(GifCommand::Send {
            conv: conv.clone(),
            local_id,
            gif,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Account;
    use crate::event::ClientEvent;
    use crate::ids::UserId;

    #[test]
    fn favourites_are_kept_once_and_saved() {
        let mut s = State::new();
        let sticker = StickerInfo {
            id: 5,
            ..StickerInfo::default()
        };
        assert_eq!(s.set_favorite_sticker(&sticker, true), None);
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert_eq!(
            s.set_favorite_sticker(&sticker, true),
            Some(Command::SetFavoriteStickers(vec![sticker.clone()]))
        );
        assert!(s.composer().is_favorite_sticker(5));
        assert_eq!(s.set_favorite_sticker(&sticker, true), None);
        assert_eq!(
            s.set_favorite_sticker(&sticker, false),
            Some(Command::SetFavoriteStickers(Vec::new()))
        );
    }
}
