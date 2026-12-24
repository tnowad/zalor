//! What the composer sends and needs: formatted text with mentions, quotes, stickers, quick
//! messages and group members (for `@` suggestions).
//!
//! Offsets in [`TextStyle`] and [`Mention`] are **UTF-16 code units**, as on the wire (Zalo's
//! clients are JavaScript and index strings by UTF-16 units; docs/re/rich-text.md). Use
//! [`utf16_to_byte`] and [`byte_to_utf16`] to convert.

use std::collections::{HashMap, HashSet};

use crate::event::Command;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

// ---- text offsets ------------------------------------------------------------------------------

/// Length of `s` in UTF-16 code units.
pub fn utf16_len(s: &str) -> u32 {
    u32::try_from(s.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// The UTF-16 offset of byte offset `byte` of `s` (clamped to the end; a byte inside a character
/// counts from that character's start).
pub fn byte_to_utf16(s: &str, byte: usize) -> u32 {
    let mut at = byte.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    utf16_len(&s[..at])
}

/// The byte offset of UTF-16 offset `unit` of `s`. An offset in the middle of a surrogate pair
/// rounds up to the end of that character; offsets past the end give `s.len()`.
pub fn utf16_to_byte(s: &str, unit: u32) -> usize {
    let mut units = 0u32;
    for (byte, c) in s.char_indices() {
        if units >= unit {
            return byte;
        }
        units += u32::try_from(c.len_utf16()).unwrap_or(2);
    }
    s.len()
}

// ---- formatted text ----------------------------------------------------------------------------

/// A text style code (`st`) of `textProperties.styles[]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum StyleKind {
    Bold,
    Italic,
    Underline,
    Strike,
    /// `c_rrggbb`: a text colour, `0xRRGGBB`.
    Color(u32),
    /// `f_<px>`: a font size in pixels (the official sizes are 13 "small" and 18 "big").
    Size(u8),
    /// `lst_1`: the lines are a bulleted list.
    BulletList,
    /// `lst_2`: the lines are a numbered list.
    NumberedList,
    /// `ind_<n>`: the lines are indented; `n` is the wire number (10 per level).
    Indent(u16),
}

impl StyleKind {
    /// The wire code.
    pub fn code(self) -> String {
        match self {
            Self::Bold => "b".into(),
            Self::Italic => "i".into(),
            Self::Underline => "u".into(),
            Self::Strike => "s".into(),
            Self::Color(rgb) => format!("c_{:06x}", rgb & 0x00ff_ffff),
            Self::Size(px) => format!("f_{px}"),
            Self::BulletList => "lst_1".into(),
            Self::NumberedList => "lst_2".into(),
            Self::Indent(n) => format!("ind_{n}"),
        }
    }

    /// Parses a wire code; `None` for codes zalor does not know.
    pub fn parse(code: &str) -> Option<Self> {
        Some(match code {
            "b" => Self::Bold,
            "i" => Self::Italic,
            "u" => Self::Underline,
            "s" => Self::Strike,
            "lst_1" => Self::BulletList,
            "lst_2" => Self::NumberedList,
            _ => {
                if let Some(hex) = code.strip_prefix("c_") {
                    let hex = hex.trim_start_matches('#');
                    if hex.len() != 6 {
                        return None;
                    }
                    Self::Color(u32::from_str_radix(hex, 16).ok()?)
                } else if let Some(px) = code.strip_prefix("f_") {
                    Self::Size(px.parse().ok()?)
                } else {
                    Self::Indent(code.strip_prefix("ind_")?.parse().ok()?)
                }
            }
        })
    }

    /// Whether the style applies to whole lines (lists, indent) rather than characters.
    pub fn is_line_style(self) -> bool {
        matches!(
            self,
            Self::BulletList | Self::NumberedList | Self::Indent(_)
        )
    }
}

/// One `textProperties.styles[]` entry: `kind` on `len` UTF-16 units from `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TextStyle {
    pub start: u32,
    pub len: u32,
    pub kind: StyleKind,
}

/// What a mention points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MentionKind {
    /// One member (wire `type` 0).
    User,
    /// `@All` (wire `type` 1, uid `"-1"`).
    All,
}

/// One `mentionInfo[]` entry: `len` UTF-16 units from `pos` mention `uid`.
#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Mention {
    /// The member's uid, or [`Mention::ALL_UID`] for `@All`.
    pub uid: String,
    pub pos: u32,
    pub len: u32,
    pub kind: MentionKind,
}

zalo_redact::redacted_debug!(struct Mention { pos, len });

impl Mention {
    /// The uid Zalo uses for `@All`.
    pub const ALL_UID: &'static str = "-1";

    /// The wire `type`.
    pub fn wire_type(&self) -> i64 {
        match self.kind {
            MentionKind::User => 0,
            MentionKind::All => 1,
        }
    }
}

/// Text with styles and mentions, and for a received (or pending) reply the quoted message.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RichText {
    pub text: String,
    pub styles: Vec<TextStyle>,
    pub mentions: Vec<Mention>,
    /// The message this one replies to, as the log shows it. Sending a reply takes a [`Quote`]
    /// instead; this field is for display only.
    pub quote: Option<crate::content::ReplyQuote>,
    /// The sender marked the message important or urgent.
    #[serde(default)]
    pub urgency: Option<crate::urgency::Urgency>,
    /// Chips an Official Account offers with the message; received only.
    #[serde(default)]
    pub quick_replies: Vec<crate::QuickReply>,
}

zalo_redact::redacted_debug!(
    struct RichText {}
);

impl RichText {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// No styles and no mentions.
    pub fn is_plain(&self) -> bool {
        self.styles.is_empty() && self.mentions.is_empty()
    }

    /// Drops entries that fall outside the text or are empty, so a bad payload cannot panic a
    /// renderer.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let total = utf16_len(&self.text);
        self.styles
            .retain(|s| s.len > 0 && s.start.checked_add(s.len).is_some_and(|e| e <= total));
        self.mentions
            .retain(|m| m.len > 0 && m.pos.checked_add(m.len).is_some_and(|e| e <= total));
        self
    }
}

/// The message a reply quotes (the send API's `qmsg*` fields).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Quote {
    /// `qmsgId`: the quoted message's server id.
    pub msg: MsgId,
    /// `qmsgCliId`: its client id (0 when unknown).
    pub cli_msg_id: u64,
    /// `qmsgOwner`: its sender.
    pub owner: UserId,
    /// `qmsgTs`.
    pub ts: Timestamp,
    /// `qmsgType`: PC's client message type (`CLI_MSG_TYPE_*`: text 1, photo 32, sticker 36, video 44, file 46).
    pub msg_type: i64,
    /// `qmsg`: the quoted text (empty for non-text messages).
    pub text: String,
    /// What the chip above the input shows (`"[Sticker]"`, the text, ...).
    pub preview: String,
    /// The selected part of `text` this reply quotes ("quote selected content"); `preview` is
    /// then that part.
    #[serde(default)]
    pub partial: Option<crate::partial_quote::PartialQuote>,
}

zalo_redact::redacted_debug!(struct Quote { msg, cli_msg_id, owner, ts, msg_type });

// ---- stickers and quick messages ---------------------------------------------------------------

/// A sticker pack (category) of the user's sticker panel.
#[derive(Clone, PartialEq, Eq)]
pub struct StickerPack {
    pub id: u64,
    pub name: String,
    /// The pack's tab icon.
    pub icon_url: Option<String>,
    /// How many stickers the pack has (`totalImage`), so the panel can size its section before
    /// the stickers arrive.
    pub total: usize,
}

zalo_redact::redacted_debug!(struct StickerPack { id, total });

/// A catalogue sticker: what sending it needs and where its picture is.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StickerInfo {
    pub id: u64,
    pub cate_id: u64,
    /// The wire `type`.
    pub kind: i64,
    /// A still picture (WebP or PNG).
    pub url: Option<String>,
    /// The animation's sprite sheet, if any.
    pub sprite_url: Option<String>,
    /// The sticker's keyword/description.
    pub text: String,
    /// Pictures side by side in the sprite sheet (`totalFrames`); below 2 the sticker is still.
    pub total_frames: u32,
    /// Milliseconds one frame stays (`duration`); 0 means the default.
    pub interval_ms: u32,
    /// The frame shown at rest (`fkey`).
    pub fkey: u32,
}

zalo_redact::redacted_debug!(struct StickerInfo { id, cate_id, kind, total_frames, interval_ms });

/// A saved quick message ("tin nhắn nhanh"), inserted by typing `/keyword`.
#[derive(Clone, PartialEq, Eq)]
pub struct QuickMessage {
    pub id: u64,
    pub keyword: String,
    pub text: String,
    /// A picture is attached (kept as is when the text is edited; this client cannot add one).
    pub media: bool,
}

zalo_redact::redacted_debug!(struct QuickMessage { id, media });

/// Members of a group, for `@` suggestions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupMembers {
    pub members: Vec<UserId>,
    pub admins: Vec<UserId>,
    pub owner: Option<UserId>,
}

/// The composer's data in [`crate::State`].
#[derive(Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one 'asked already' flag per list"
)]
pub struct ComposerData {
    members: HashMap<ConvId, GroupMembers>,
    members_requested: HashSet<ConvId>,
    packs: Option<Vec<StickerPack>>,
    packs_requested: bool,
    stickers: HashMap<u64, StickerInfo>,
    pack_stickers: HashMap<u64, Vec<u64>>,
    pack_requested: HashSet<u64>,
    search: Option<(String, Option<Vec<u64>>)>,
    /// Stickers whose detail was asked for (received stickers are shown from it).
    detail_requested: HashSet<u64>,
    /// Packs seen in messages that the user may not have: name and size, once loaded.
    pack_info: HashMap<u64, StickerPack>,
    pack_info_requested: HashSet<u64>,
    /// Packs the server did not know.
    pack_missing: HashSet<u64>,
    suggest_keywords: Option<crate::sticker::SuggestKeywords>,
    suggest_keywords_requested: bool,
    /// Suggested stickers by keyword (`None` while loading).
    suggestions: HashMap<String, Option<Vec<u64>>>,
    recent: Vec<StickerInfo>,
    favorites: Vec<StickerInfo>,
    store: Option<Vec<StickerPack>>,
    store_requested: bool,
    quick: Option<Vec<QuickMessage>>,
    quick_requested: bool,
}

zalo_redact::redacted_debug!(struct ComposerData { packs_requested, store_requested, quick_requested });

impl ComposerData {
    /// Members of group `conv`, once loaded.
    pub fn members(&self, conv: &ConvId) -> Option<&GroupMembers> {
        self.members.get(conv)
    }

    /// Adds `users` to the loaded member list of group `conv` (people just invited).
    pub(crate) fn add_members(&mut self, conv: &ConvId, users: &[UserId]) {
        if let Some(m) = self.members.get_mut(conv) {
            for u in users {
                if !m.members.contains(u) {
                    m.members.push(u.clone());
                }
            }
        }
    }

    /// The sticker packs, once loaded.
    pub fn sticker_packs(&self) -> Option<&[StickerPack]> {
        self.packs.as_deref()
    }

    pub fn sticker(&self, id: u64) -> Option<&StickerInfo> {
        self.stickers.get(&id)
    }

    /// The stickers of pack `id`, once loaded.
    pub fn pack_stickers(&self, id: u64) -> Option<impl Iterator<Item = &StickerInfo>> {
        self.pack_stickers
            .get(&id)
            .map(|ids| ids.iter().filter_map(|i| self.stickers.get(i)))
    }

    /// The last sticker search: its keyword and, once answered, the stickers found.
    pub fn sticker_search(&self) -> Option<(&str, Option<Vec<&StickerInfo>>)> {
        self.search.as_ref().map(|(k, ids)| {
            (
                k.as_str(),
                ids.as_ref()
                    .map(|ids| ids.iter().filter_map(|i| self.stickers.get(i)).collect()),
            )
        })
    }

    /// A pack of the user or one asked for with `Self::request_pack_info`.
    pub fn sticker_pack(&self, id: u64) -> Option<&StickerPack> {
        self.packs
            .as_deref()
            .and_then(|p| p.iter().find(|p| p.id == id))
            .or_else(|| self.pack_info.get(&id))
    }

    /// The server has no such pack.
    pub fn sticker_pack_missing(&self, id: u64) -> bool {
        self.pack_missing.contains(&id)
    }

    /// The stickers used last, most recent first.
    pub fn recent_stickers(&self) -> &[StickerInfo] {
        &self.recent
    }

    /// The keyword `text` gets sticker suggestions for, once the keyword list is loaded.
    pub fn suggestion_keyword(&self, text: &str) -> Option<String> {
        self.suggest_keywords.as_ref()?.matching(text)
    }

    /// The suggested stickers for `keyword`, once answered (at most
    /// [`crate::sticker::MAX_SUGGESTED`]).
    pub fn suggested_stickers(&self, keyword: &str) -> Vec<&StickerInfo> {
        self.suggestions
            .get(keyword)
            .and_then(Option::as_ref)
            .map(|ids| ids.iter().filter_map(|i| self.stickers.get(i)).collect())
            .unwrap_or_default()
    }

    /// The quick messages, once loaded.
    pub fn quick_messages(&self) -> Option<&[QuickMessage]> {
        self.quick.as_deref()
    }

    // ---- requests (each asked for once per session) -------------------------------------------

    pub(crate) fn request_members(&mut self, conv: &ConvId) -> Option<Command> {
        self.members_requested
            .insert(conv.clone())
            .then(|| Command::LoadGroupMembers { conv: conv.clone() })
    }

    pub(crate) fn request_packs(&mut self) -> Option<Command> {
        (!std::mem::replace(&mut self.packs_requested, true)).then_some(Command::LoadStickerPacks)
    }

    pub(crate) fn request_pack(&mut self, pack: u64) -> Option<Command> {
        self.pack_requested
            .insert(pack)
            .then_some(Command::LoadStickers { pack })
    }

    pub(crate) fn search_stickers(&mut self, keyword: &str) -> Option<Command> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            self.search = None;
            return None;
        }
        if self.search.as_ref().is_some_and(|(k, _)| k == keyword) {
            return None;
        }
        self.search = Some((keyword.to_owned(), None));
        Some(Command::SearchStickers {
            keyword: keyword.to_owned(),
        })
    }

    /// Asks for the detail of a sticker not known yet (once).
    pub(crate) fn request_sticker(&mut self, cate_id: u64, id: u64) -> Option<Command> {
        (!self.stickers.contains_key(&id) && self.detail_requested.insert(id))
            .then_some(Command::LoadSticker { cate_id, id })
    }

    pub(crate) fn request_pack_info(&mut self, id: u64) -> Option<Command> {
        (self.sticker_pack(id).is_none()
            && !self.pack_missing.contains(&id)
            && self.pack_info_requested.insert(id))
        .then_some(Command::LoadStickerPackInfo { id })
    }

    /// The commands the text typed in the input needs for sticker suggestions: the keyword list
    /// once, then the suggestions for the matching keyword once.
    pub(crate) fn suggest_for(&mut self, text: &str) -> Vec<Command> {
        let mut out = Vec::new();
        if !std::mem::replace(&mut self.suggest_keywords_requested, true) {
            out.push(Command::LoadSuggestKeywords);
        }
        if let Some(keyword) = self.suggestion_keyword(text)
            && !self.suggestions.contains_key(&keyword)
        {
            self.suggestions.insert(keyword.clone(), None);
            out.push(Command::SuggestStickers { keyword });
        }
        out
    }

    pub(crate) fn request_quick_messages(&mut self) -> Option<Command> {
        (!std::mem::replace(&mut self.quick_requested, true)).then_some(Command::LoadQuickMessages)
    }

    // ---- events ------------------------------------------------------------------------------

    pub(crate) fn members_loaded(&mut self, conv: ConvId, members: GroupMembers) {
        self.members.insert(conv, members);
    }

    pub(crate) fn packs_loaded(&mut self, packs: Vec<StickerPack>) {
        self.packs = Some(packs);
    }

    pub(crate) fn stickers_loaded(&mut self, pack: u64, stickers: Vec<StickerInfo>) {
        let ids = stickers.iter().map(|s| s.id).collect();
        self.remember(stickers);
        self.pack_stickers.insert(pack, ids);
    }

    pub(crate) fn search_loaded(&mut self, keyword: &str, stickers: Vec<StickerInfo>) {
        let ids: Vec<u64> = stickers.iter().map(|s| s.id).collect();
        self.remember(stickers);
        if let Some((k, found)) = &mut self.search
            && k == keyword
        {
            *found = Some(ids);
        }
    }

    pub(crate) fn pack_info_loaded(&mut self, pack: StickerPack) {
        self.pack_info.insert(pack.id, pack);
    }

    pub(crate) fn sticker_loaded(&mut self, sticker: StickerInfo) {
        self.stickers.insert(sticker.id, sticker);
    }

    pub(crate) fn suggest_keywords_loaded(&mut self, keywords: Vec<String>, max_words: u32) {
        self.suggest_keywords = Some(crate::sticker::SuggestKeywords::new(keywords, max_words));
    }

    pub(crate) fn suggestions_loaded(&mut self, keyword: String, stickers: Vec<StickerInfo>) {
        let ids = stickers
            .iter()
            .take(crate::sticker::MAX_SUGGESTED)
            .map(|s| s.id)
            .collect();
        self.remember(stickers);
        self.suggestions.insert(keyword, Some(ids));
    }

    pub(crate) fn recent_loaded(&mut self, recent: Vec<StickerInfo>) {
        self.recent = recent;
        self.recent.truncate(crate::sticker::MAX_RECENT);
    }

    pub(crate) fn used(&mut self, sticker: &StickerInfo) {
        crate::sticker::push_recent(&mut self.recent, sticker);
    }

    /// The favourite stickers, newest first.
    pub fn favorite_stickers(&self) -> &[StickerInfo] {
        &self.favorites
    }

    pub fn is_favorite_sticker(&self, id: u64) -> bool {
        self.favorites.iter().any(|s| s.id == id)
    }

    /// Adds or removes a favourite; the new list when it changed.
    pub(crate) fn set_favorite(
        &mut self,
        sticker: &StickerInfo,
        on: bool,
    ) -> Option<Vec<StickerInfo>> {
        if self.is_favorite_sticker(sticker.id) == on {
            return None;
        }
        if on {
            self.favorites.insert(0, sticker.clone());
            self.favorites.truncate(crate::sticker::MAX_FAVORITES);
        } else {
            self.favorites.retain(|s| s.id != sticker.id);
        }
        Some(self.favorites.clone())
    }

    pub(crate) fn favorites_loaded(&mut self, list: Vec<StickerInfo>) {
        self.favorites = list;
    }

    /// The store's packs, once loaded.
    pub fn sticker_store(&self) -> Option<&[StickerPack]> {
        self.store.as_deref()
    }

    pub(crate) fn request_store(&mut self) -> Option<Command> {
        (!std::mem::replace(&mut self.store_requested, true)).then_some(Command::LoadStickerStore)
    }

    pub(crate) fn store_loaded(&mut self, packs: Vec<StickerPack>) {
        self.store = Some(packs);
    }

    pub(crate) fn quick_loaded(&mut self, list: Vec<QuickMessage>) {
        self.quick = Some(list);
    }

    fn remember(&mut self, stickers: Vec<StickerInfo>) {
        for s in stickers {
            self.stickers.insert(s.id, s);
        }
    }

    /// A failed load may be retried (the next request asks again).
    pub(crate) fn load_failed(&mut self, what: &ComposerLoad) {
        match what {
            ComposerLoad::Members(conv) => {
                self.members_requested.remove(conv);
            }
            ComposerLoad::StickerPacks => self.packs_requested = false,
            ComposerLoad::StickerStore => self.store_requested = false,
            ComposerLoad::PackEdit => {}
            ComposerLoad::Stickers(pack) => {
                self.pack_requested.remove(pack);
            }
            ComposerLoad::Search(keyword) => {
                if self.search.as_ref().is_some_and(|(k, _)| k == keyword) {
                    self.search = Some((keyword.clone(), Some(Vec::new())));
                }
            }
            ComposerLoad::QuickMessages => self.quick_requested = false,
            ComposerLoad::Sticker(id) => {
                self.detail_requested.remove(id);
            }
            ComposerLoad::PackInfo(id) => {
                self.pack_missing.insert(*id);
            }
            ComposerLoad::SuggestKeywords => self.suggest_keywords_requested = false,
            ComposerLoad::Suggest(keyword) => {
                self.suggestions.remove(keyword);
            }
        }
    }
}

/// What a [`crate::ClientEvent::ComposerLoadFailed`] was loading.
#[derive(Clone, PartialEq, Eq)]
pub enum ComposerLoad {
    Members(ConvId),
    StickerPacks,
    Stickers(u64),
    Search(String),
    QuickMessages,
    /// One sticker's detail.
    Sticker(u64),
    /// A pack's name and size (a failure means the pack does not exist).
    PackInfo(u64),
    SuggestKeywords,
    Suggest(String),
    StickerStore,
    /// A change to the pack list did not go through.
    PackEdit,
}

zalo_redact::redacted_debug!(
    enum ComposerLoad {
        Members,
        StickerPacks,
        Stickers,
        Search,
        QuickMessages,
        Sticker,
        PackInfo,
        SuggestKeywords,
        Suggest,
        StickerStore,
        PackEdit,
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{
        Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, DeliveryStatus,
        LocalId, MessageBody, MsgId, State, Timestamp, UserId,
    };

    fn state() -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let g = ConvId::new("g:1");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            g.clone(),
            ConversationKind::Group { member_count: 2 },
            "Nhóm",
        )]));
        (s, g)
    }

    fn quote() -> Quote {
        Quote {
            msg: MsgId::new("9"),
            cli_msg_id: 0,
            owner: UserId::new("7"),
            ts: Timestamp(1),
            msg_type: 1,
            text: "gốc".into(),
            preview: "gốc".into(),
            partial: None,
        }
    }

    #[test]
    fn plain_text_without_quote_goes_as_send_text() {
        let (mut s, g) = state();
        let c = s.send_rich(&g, RichText::plain("chào"), None, Timestamp(10));
        assert!(matches!(c, Some(Command::SendText { .. })), "{c:?}");
    }

    #[test]
    fn rich_send_retry_keeps_styles_and_quote() {
        let (mut s, g) = state();
        let text = RichText {
            quick_replies: Vec::new(),
            text: "@An ơi".into(),
            styles: vec![TextStyle {
                start: 4,
                len: 2,
                kind: StyleKind::Bold,
            }],
            mentions: vec![Mention {
                uid: "7".into(),
                pos: 0,
                len: 3,
                kind: MentionKind::User,
            }],
            quote: None,
            urgency: None,
        };
        let Some(Command::SendRich {
            local_id,
            text: sent,
            quote: q,
            ..
        }) = s.send_rich(&g, text.clone(), Some(quote()), Timestamp(10))
        else {
            panic!("expected SendRich");
        };
        assert_eq!(sent, text);
        assert_eq!(q, Some(quote()));
        let m = s.messages(&g).unwrap().last().unwrap();
        // The pending row shows the quote; the send carries the wire quote separately.
        let MessageBody::RichText(shown) = &m.body else {
            panic!("a reply is rich text");
        };
        assert_eq!(
            shown.quote.as_ref().map(|q| q.text.as_str()),
            Some(quote().preview.as_str())
        );
        assert_eq!(
            RichText {
                quote: None,
                ..shown.clone()
            },
            text
        );
        assert_eq!(m.body.preview_text(), "@An ơi");
        s.apply(ClientEvent::SendFailed {
            conv: g.clone(),
            local_id,
            reason: "x".into(),
        });
        let Some(Command::SendRich {
            text: again,
            quote: q,
            ..
        }) = s.retry_send(&g, local_id)
        else {
            panic!("expected a SendRich retry");
        };
        assert_eq!((again, q), (text, Some(quote())));
        assert_eq!(
            s.messages(&g).unwrap().last().unwrap().status,
            DeliveryStatus::Pending
        );
    }

    #[test]
    fn sticker_send_and_retry() {
        let (mut s, g) = state();
        let sticker = StickerInfo {
            id: 5,
            cate_id: 6,
            kind: 7,
            url: Some("https://s/5".into()),
            ..StickerInfo::default()
        };
        let Some(Command::SendSticker { local_id, .. }) = s.send_sticker(
            &g,
            sticker.clone(),
            crate::sticker::StickerSource::Panel,
            Timestamp(10),
        ) else {
            panic!("expected SendSticker");
        };
        assert!(matches!(
            s.messages(&g).unwrap().last().unwrap().body,
            MessageBody::Sticker(crate::Sticker { id: 5, .. })
        ));
        s.apply(ClientEvent::SendFailed {
            conv: g.clone(),
            local_id,
            reason: "x".into(),
        });
        assert_eq!(
            s.retry_send(&g, local_id),
            Some(Command::SendSticker {
                conv: g.clone(),
                local_id,
                sticker,
                source: crate::sticker::StickerSource::Panel,
            })
        );
        assert_eq!(s.retry_send(&g, LocalId(1)), None);
    }

    #[test]
    fn composer_loads_are_asked_once_and_retried_after_failure() {
        let (mut s, g) = state();
        assert_eq!(
            s.request_group_members(&g),
            Some(Command::LoadGroupMembers { conv: g.clone() })
        );
        assert_eq!(s.request_group_members(&g), None);
        assert_eq!(s.request_sticker_packs(), Some(Command::LoadStickerPacks));
        assert_eq!(s.request_sticker_packs(), None);
        s.apply(ClientEvent::ComposerLoadFailed {
            what: ComposerLoad::StickerPacks,
            reason: "x".into(),
        });
        assert_eq!(s.request_sticker_packs(), Some(Command::LoadStickerPacks));
        assert_eq!(
            s.request_sticker_pack(3),
            Some(Command::LoadStickers { pack: 3 })
        );
        assert_eq!(s.request_sticker_pack(3), None);
        assert_eq!(
            s.search_stickers(" mèo "),
            Some(Command::SearchStickers {
                keyword: "mèo".into()
            })
        );
        assert_eq!(s.search_stickers("mèo"), None);
        assert_eq!(s.composer().sticker_search(), Some(("mèo", None)));
        s.apply(ClientEvent::StickerSearchLoaded {
            keyword: "mèo".into(),
            stickers: vec![StickerInfo {
                id: 1,
                cate_id: 2,
                kind: 7,
                url: None,
                ..StickerInfo::default()
            }],
        });
        assert_eq!(s.composer().sticker_search().unwrap().1.unwrap().len(), 1);
        s.apply(ClientEvent::StickersLoaded {
            pack: 3,
            stickers: vec![],
        });
        assert_eq!(s.composer().pack_stickers(3).unwrap().count(), 0);
        assert_eq!(s.request_quick_messages(), Some(Command::LoadQuickMessages));
        // 1-1 chats have no members to load.
        assert_eq!(s.request_group_members(&ConvId::new("u:1")), None);
    }

    #[test]
    fn utf16_offsets_count_surrogate_pairs() {
        let s = "Chào 👋 bạn";
        assert_eq!(utf16_len(s), 11);
        let wave = s.find('👋').unwrap();
        assert_eq!(byte_to_utf16(s, wave), 5);
        assert_eq!(byte_to_utf16(s, wave + 4), 7);
        assert_eq!(utf16_to_byte(s, 5), wave);
        assert_eq!(utf16_to_byte(s, 6), wave + 4, "mid-pair rounds up");
        assert_eq!(utf16_to_byte(s, 7), wave + 4);
        assert_eq!(utf16_to_byte(s, 99), s.len());
    }

    #[test]
    fn style_codes_round_trip() {
        for kind in [
            StyleKind::Bold,
            StyleKind::Italic,
            StyleKind::Underline,
            StyleKind::Strike,
            StyleKind::Color(0x00db_342e),
            StyleKind::Size(18),
            StyleKind::BulletList,
            StyleKind::NumberedList,
            StyleKind::Indent(20),
        ] {
            assert_eq!(StyleKind::parse(&kind.code()), Some(kind));
        }
        assert_eq!(StyleKind::Color(0x0015_a85f).code(), "c_15a85f");
        assert_eq!(StyleKind::parse("c_zz0000"), None);
        assert_eq!(StyleKind::parse("x"), None);
    }

    #[test]
    fn received_sticker_detail_is_asked_once_and_kept() {
        let (mut s, _) = state();
        assert_eq!(
            s.request_sticker(6, 5),
            Some(Command::LoadSticker { cate_id: 6, id: 5 })
        );
        assert_eq!(s.request_sticker(6, 5), None);
        s.apply(ClientEvent::ComposerLoadFailed {
            what: ComposerLoad::Sticker(5),
            reason: "x".into(),
        });
        assert!(s.request_sticker(6, 5).is_some(), "retried after a failure");
        s.apply(ClientEvent::StickerLoaded(StickerInfo {
            id: 5,
            cate_id: 6,
            total_frames: 8,
            ..StickerInfo::default()
        }));
        assert_eq!(s.composer().sticker(5).unwrap().total_frames, 8);
        assert_eq!(s.request_sticker(6, 5), None, "known now");
    }

    #[test]
    fn typing_a_keyword_asks_for_suggestions_once() {
        let (mut s, _) = state();
        assert_eq!(
            s.suggest_stickers_for("hello"),
            [Command::LoadSuggestKeywords]
        );
        assert!(
            s.suggest_stickers_for("hello").is_empty(),
            "keywords asked once"
        );
        s.apply(ClientEvent::SuggestKeywordsLoaded {
            keywords: vec!["hello".into()],
            max_words: 2,
        });
        assert!(s.suggest_stickers_for("hi").is_empty());
        assert_eq!(
            s.suggest_stickers_for("Hello"),
            [Command::SuggestStickers {
                keyword: "hello".into()
            }]
        );
        assert!(s.suggest_stickers_for("hello").is_empty(), "asked once");
        assert!(s.composer().suggested_stickers("hello").is_empty());
        let stickers: Vec<StickerInfo> = (1..=6)
            .map(|id| StickerInfo {
                id,
                ..StickerInfo::default()
            })
            .collect();
        s.apply(ClientEvent::StickerSuggestionsLoaded {
            keyword: "hello".into(),
            stickers,
        });
        let ids: Vec<u64> = s
            .composer()
            .suggested_stickers("hello")
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, [1, 2, 3, 4], "the first four are shown");
        assert_eq!(s.composer().suggestion_keyword("hello there"), None);
    }

    #[test]
    fn sending_moves_the_sticker_to_the_front_of_the_recent_list() {
        let (mut s, g) = state();
        for id in [1, 2, 1] {
            let sticker = StickerInfo {
                id,
                ..StickerInfo::default()
            };
            s.send_sticker(
                &g,
                sticker,
                crate::sticker::StickerSource::Panel,
                Timestamp(10),
            );
        }
        let ids: Vec<u64> = s
            .composer()
            .recent_stickers()
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn sanitize_drops_out_of_range_entries() {
        let r = RichText {
            quick_replies: Vec::new(),
            text: "abc".into(),
            styles: vec![
                TextStyle {
                    start: 0,
                    len: 3,
                    kind: StyleKind::Bold,
                },
                TextStyle {
                    start: 2,
                    len: 5,
                    kind: StyleKind::Italic,
                },
            ],
            mentions: vec![Mention {
                uid: "1".into(),
                pos: 0,
                len: 0,
                kind: MentionKind::User,
            }],
            quote: None,
            urgency: None,
        }
        .sanitized();
        assert_eq!(r.styles.len(), 1);
        assert!(r.mentions.is_empty());
    }
}
