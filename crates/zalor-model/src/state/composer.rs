//! What the composer offers: members, stickers and quick messages.

use super::State;
use crate::compose::ComposerData;
use crate::domain::Conversation;
use crate::event::{ClientEvent, Command};
use crate::ids::ConvId;
use crate::system_line::encode;

impl State {
    /// The composer's data: group members, stickers, quick messages.
    pub fn composer(&self) -> &ComposerData {
        &self.composer
    }

    /// Asks for the members of group `conv` once (for `@` suggestions).
    pub fn request_group_members(&mut self, conv: &ConvId) -> Option<Command> {
        self.account()?;
        if !self
            .conversations
            .get(conv)
            .is_some_and(Conversation::is_group)
        {
            return None;
        }
        self.composer.request_members(conv)
    }

    /// Asks for the sticker packs once.
    pub fn request_sticker_packs(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_packs()
    }

    /// Asks for the stickers of `pack` once.
    pub fn request_sticker_pack(&mut self, pack: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_pack(pack)
    }

    /// Searches stickers for `keyword` (a blank keyword clears the search).
    pub fn search_stickers(&mut self, keyword: &str) -> Option<Command> {
        self.account()?;
        self.composer.search_stickers(keyword)
    }

    /// Asks for the detail of a sticker that a message shows (once per sticker).
    pub fn request_sticker(&mut self, cate_id: u64, id: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_sticker(cate_id, id)
    }

    /// Asks for the name and size of a pack that a message's sticker belongs to.
    pub fn request_sticker_pack_info(&mut self, id: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_pack_info(id)
    }

    /// Whether what is typed or read in `conv` may be sent somewhere to look it up (a link's
    /// preview, sticker suggestions, a translation). Only where the chat is known not to be
    /// end-to-end encrypted: nothing leaves an encrypted chat before the person sends it, nor
    /// while it is not known which kind the chat is.
    pub fn may_look_up(&self, conv: &ConvId) -> bool {
        let group = self
            .conversation(conv)
            .is_none_or(crate::Conversation::is_group);
        let (peers, groups) = self.e2ee_listed;
        let listed = if group { groups } else { peers };
        listed && self.e2ee(conv).is_none() && !self.security_notice(conv).is_some_and(|n| n.off)
    }

    /// What the text typed in the input needs for sticker suggestions (see
    /// [`ComposerData::suggestion_keyword`] for the result).
    pub fn suggest_stickers_for(&mut self, conv: &ConvId, text: &str) -> Vec<Command> {
        if self.account().is_none() {
            return Vec::new();
        }
        let ask = self.may_look_up(conv);
        self.composer.suggest_for(text, ask)
    }

    /// Asks for the quick messages once.
    pub fn request_quick_messages(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_quick_messages()
    }

    /// The composer events of [`Self::apply`].
    pub(super) fn apply_composer(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::GroupMembersLoaded {
                conv,
                members,
                profiles,
            } => {
                for p in profiles {
                    self.put_profile(p, false);
                }
                self.composer.members_loaded(conv, members);
            }
            ClientEvent::StickerPacksLoaded(packs) => self.composer.packs_loaded(packs),
            ClientEvent::StickersLoaded { pack, stickers } => {
                self.composer.stickers_loaded(pack, stickers);
            }
            ClientEvent::StickerSearchLoaded { keyword, stickers } => {
                self.composer.search_loaded(&keyword, stickers);
            }
            ClientEvent::StickerLoaded(sticker) => self.composer.sticker_loaded(sticker),
            ClientEvent::StickerPackLoaded(pack) => self.composer.pack_info_loaded(pack),
            ClientEvent::SuggestKeywordsLoaded {
                keywords,
                max_words,
            } => self.composer.suggest_keywords_loaded(keywords, max_words),
            ClientEvent::StickerSuggestionsLoaded { keyword, stickers } => {
                self.composer.suggestions_loaded(keyword, stickers);
            }
            ClientEvent::RecentStickersLoaded(list) => self.composer.recent_loaded(list),
            ClientEvent::FavoriteStickersLoaded(list) => self.composer.favorites_loaded(list),
            ClientEvent::StickerStoreLoaded(packs) => self.composer.store_loaded(packs),
            ClientEvent::MyStickersLoaded(my) => self.composer.my_stickers_loaded(my),
            ClientEvent::QuickMessagesLoaded(list) => self.composer.quick_loaded(list),
            ClientEvent::QuickMessageChanged { op, error } => self.quick_changed(op, error),
            ClientEvent::DraftsLoaded(list) => self.drafts_read(list),
            ClientEvent::DraftsRecovered(list) => self.drafts_recovered(list),
            ClientEvent::AtRest(at_rest) => self.at_rest = Some(at_rest),
            ClientEvent::WritingLoaded(data) => self.writing_read(*data),
            ClientEvent::RecentSearchesLoaded(list) => self.recent_searches_read(list),
            ClientEvent::SearchWordsLoaded(words) => self.search_words_read(words),
            ClientEvent::ComposerLoadFailed { what, reason } => {
                if what == crate::compose::ComposerLoad::PackEdit {
                    self.set_error(encode(
                        &format!("Could not change the sticker packs: {reason}"),
                        "err.sticker_packs",
                        &[("e", &reason)],
                    ));
                }
                self.composer.load_failed(&what);
            }
            _ => {}
        }
    }
}
