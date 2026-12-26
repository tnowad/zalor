//! The pictures of people and chats as the system draws them (notifications, their shortcuts and
//! bubbles, the home screen): the photo where it is on disk, else what the app itself shows, the
//! initials on a colour or the composite of a group's first members.
//!
//! An [`Avatar::draw`] string is either a file path or tiles for Java to draw (`Faces.java`),
//! one a line, tab separated: x, y, side, text size, picture path, letters, bottom colour, top
//! colour, letter colour.

use std::fmt::Write as _;

use zalor_model::{Conversation, ConversationKind, SpecialChat, State, UserId};

use crate::media::avatar::{self, Slot, layout};
use crate::shell::MessageNotice;

/// The side of the drawn bitmap, and of the part a launcher's mask leaves of an adaptive icon.
const CANVAS: f32 = 192.0;
const SEEN: f32 = 128.0;
/// The width a picture is shown at: which of the host's sizes is fetched.
const PX: f32 = 160.0;
const FLAT: u32 = 0xffeb_ecf0;
const FLAT_INK: u32 = 0xff08_1b3a;

/// Somebody, or something, to show: the picture, and what to show without one.
#[derive(Clone, PartialEq, Eq)]
pub struct Face {
    /// The id that picks the colour.
    pub key: String,
    pub name: String,
    pub url: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Tile {
    Face(Face),
    /// A member who was not looked up.
    Unknown,
    /// "N members".
    Count(u32),
}

/// A picture of a person or a chat.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Avatar {
    /// Its own picture.
    url: Option<String>,
    /// Shown while that is not on disk, or when there is none: one face, or a group's members.
    tiles: Vec<Tile>,
}

zalo_redact::redacted_debug!(
    struct Face {}
);
zalo_redact::redacted_debug!(
    struct Avatar {}
);

fn real(url: Option<&str>) -> Option<String> {
    url.filter(|u| !avatar::is_default_url(u))
        .map(str::to_owned)
}

/// The address the picture at `url` is fetched by.
#[must_use]
pub fn thumb(url: &str) -> String {
    avatar::thumb_url(url, PX).into_owned()
}

/// The file of the picture at `url`, in whichever size the screens or a notification fetched:
/// `find` looks one address up in the cache.
pub fn cached(url: &str, find: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    find(&thumb(url)).or_else(|| find(url)).or_else(|| {
        [120.0, 240.0]
            .into_iter()
            .find_map(|px| find(&avatar::thumb_url(url, px)))
    })
}

impl Avatar {
    #[must_use]
    pub fn person(key: &str, name: &str, url: Option<&str>) -> Self {
        Self {
            url: real(url),
            tiles: vec![Tile::Face(Face {
                key: key.to_owned(),
                name: name.to_owned(),
                url: None,
            })],
        }
    }

    /// A conversation as the chat list draws it.
    #[must_use]
    pub fn chat(c: &Conversation) -> Self {
        // "My Documents" is a cloud tile of the app's own, which is not drawn here.
        if c.special == SpecialChat::MyCloud {
            return Self::default();
        }
        let mut shown = Self::person(c.id.as_str(), &c.name, c.avatar_url.as_deref());
        if let ConversationKind::Group { member_count } = c.kind
            && c.avatar_url.is_none()
            && c.special == SpecialChat::None
        {
            let tiles: Vec<Tile> = avatar::group_slots(&c.top_members, member_count)
                .into_iter()
                .map(|slot| match slot {
                    Slot::Member(m) => Tile::Face(Face {
                        key: m.key.to_owned(),
                        name: m.name.to_owned(),
                        url: real(m.url),
                    }),
                    Slot::Unknown => Tile::Unknown,
                    Slot::Counter(n) => Tile::Count(n),
                })
                .collect();
            if !tiles.is_empty() {
                shown.tiles = tiles;
            }
        }
        shown
    }

    /// Every address this picture is made of.
    fn urls(&self) -> impl Iterator<Item = &str> {
        let own = self.url.as_deref();
        let members = self.tiles.iter().filter_map(move |t| match t {
            Tile::Face(f) if own.is_none() => f.url.as_deref(),
            _ => None,
        });
        own.into_iter().chain(members)
    }

    /// What to fetch: the addresses of which no size is on disk.
    pub fn missing(&self, find: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
        self.urls()
            .filter(|url| cached(url, find).is_none())
            .map(thumb)
            .collect()
    }

    /// Whether the picture fetched by `fetched` is part of this one.
    #[must_use]
    pub fn uses(&self, fetched: &str) -> bool {
        self.urls().any(|url| thumb(url) == fetched)
    }

    /// What Java shows now, with what is on disk now.
    pub fn draw(&self, find: &dyn Fn(&str) -> Option<String>) -> String {
        if let Some(path) = self.url.as_deref().and_then(|url| cached(url, find)) {
            return path;
        }
        let mut out = String::new();
        if let [tile] = self.tiles.as_slice() {
            push_tile(&mut out, (0.0, 0.0, CANVAS), SEEN * 0.375, tile, find);
            return out;
        }
        if self.tiles.is_empty() {
            return out;
        }
        push_tile(&mut out, (0.0, 0.0, CANVAS), 0.0, &Tile::Unknown, find);
        let places = layout::tiles(self.tiles.len(), SEEN);
        let inset = (CANVAS - SEEN) / 2.0;
        for i in layout::paint_order(&places) {
            let rect = places[i].rect;
            let side = rect.width();
            let at = (inset + rect.min.x, inset + rect.min.y, side);
            push_tile(&mut out, at, side * 0.375, &self.tiles[i], find);
        }
        out
    }
}

fn push_tile(
    out: &mut String,
    (x, y, side): (f32, f32, f32),
    font: f32,
    tile: &Tile,
    find: &dyn Fn(&str) -> Option<String>,
) {
    let (path, letters, bottom, top, ink) = match tile {
        Tile::Face(f) => {
            let path = f.url.as_deref().and_then(|url| cached(url, find));
            let (bottom, top) = avatar::gradient(avatar::palette_index(&f.key), false);
            let argb = |c: egui::Color32| u32::from_be_bytes([c.a(), c.r(), c.g(), c.b()]);
            (
                path.unwrap_or_default(),
                avatar::initials(&f.name),
                argb(bottom),
                argb(top),
                u32::MAX,
            )
        }
        Tile::Unknown => (String::new(), String::new(), FLAT, FLAT, FLAT_INK),
        Tile::Count(n) => {
            let n = if *n > 99 {
                "99+".to_owned()
            } else {
                n.to_string()
            };
            (String::new(), n, FLAT, FLAT, FLAT_INK)
        }
    };
    if !out.is_empty() {
        out.push('\n');
    }
    let _ = write!(
        out,
        "{x}\t{y}\t{side}\t{font}\t{path}\t{letters}\t{bottom:08x}\t{top:08x}\t{ink:08x}"
    );
}

/// The sender of a line.
#[derive(Clone, PartialEq, Eq)]
pub struct Sender {
    /// Their user id: which person this is for the system. Never shown.
    pub key: String,
    pub avatar: Avatar,
}

/// The pictures of one notice.
#[derive(Clone, PartialEq, Eq)]
pub struct Faces {
    pub chat: Avatar,
    pub sender: Option<Sender>,
}

zalo_redact::redacted_debug!(
    struct Sender {}
);
zalo_redact::redacted_debug!(
    struct Faces {}
);

/// The pictures `notice` may show; none with an app lock set, or of a hidden chat.
#[must_use]
pub fn faces(state: &State, notice: &MessageNotice, app_lock: bool) -> Option<Faces> {
    if app_lock || notice.private || state.is_hidden(&notice.conv) {
        return None;
    }
    let c = state.conversation(&notice.conv)?;
    if c.special == SpecialChat::MyCloud {
        return None;
    }
    let user = notice.sender.as_ref();
    // A one-to-one chat without a picture of its own shows the other person's.
    let chat = match (&c.kind, user) {
        (ConversationKind::Direct { peer }, _) if c.avatar_url.is_none() => person(state, peer),
        _ => Avatar::chat(c),
    };
    let sender = user.map(|user| Sender {
        key: user.as_str().to_owned(),
        avatar: if c.is_group() {
            person(state, user)
        } else {
            chat.clone()
        },
    });
    Some(Faces { chat, sender })
}

/// A person as the chat view draws them: the account's own picture, or their profile's (a
/// group's member list fills those in, friends or not).
fn person(state: &State, user: &UserId) -> Avatar {
    let url = state
        .account()
        .filter(|a| &a.user_id == user)
        .and_then(|a| a.avatar_url.as_deref())
        .or_else(|| state.profile(user).and_then(|p| p.avatar_url.as_deref()));
    Avatar::person(user.as_str(), state.display_name(user), url)
}

#[cfg(test)]
mod tests;
