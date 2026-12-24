//! Favourite stickers, the sticker store and the pack list's changes.

use super::State;
use crate::compose::StickerInfo;
use crate::event::Command;
use crate::sticker::PackEdit;

impl State {
    /// Adds `sticker` to the favourites or takes it out.
    pub fn set_favorite_sticker(&mut self, sticker: &StickerInfo, on: bool) -> Option<Command> {
        self.account()?;
        let list = self.composer.set_favorite(sticker, on)?;
        self.changes += 1;
        Some(Command::SetFavoriteStickers(list))
    }

    /// Asks for the store's packs unless they are loaded or on their way.
    pub fn request_sticker_store(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_store()
    }

    pub fn edit_sticker_packs(&self, edit: PackEdit) -> Option<Command> {
        self.account()?;
        Some(Command::EditStickerPacks(edit))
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
