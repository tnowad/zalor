//! The one avatar widget, drawn as the official client draws it (docs/ui-avatars.md).
//!
//! - A picture: a circle with a 1 px ring (2 px from 56 px up); the CDN size variant that fits
//!   ([`thumb_url`]); a grey disc while it loads or when it failed.
//! - No picture (or Zalo's default one): the initials on a gradient picked from the user id
//!   ([`initials`], [`palette_index`], [`gradient`]).
//! - A group without a picture: a composite of its first members, or three and a count
//!   ([`group_slots`], [`layout::tiles`]).
//! - Badges in the corner ([`Badge`]), and the cloud tile of "My Documents".
//!
//! Pictures come through [`media::texture`], which decodes off the UI thread and uploads with
//! [`crate::texture::load`], so only the avatars that are drawn are fetched.

mod latin;
pub mod layout;
#[cfg(test)]
mod tests;

use egui::{Align2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2, vec2};
use zalor_model::{Conversation, ConversationKind, SpecialChat, State, TopMember, UserId};

use crate::{icons, media, theme};

pub use layout::{Badge, size};

// ---- initials ----------------------------------------------------------------------------------

/// What is left of a word once the official `h()` has stripped it.
enum Base {
    /// An ASCII letter or digit: the word's initial.
    Letter(char),
    /// Nothing but emoji, marks and punctuation: the word adds nothing.
    Empty,
    /// It starts with another script: the whole result is `#`.
    Other,
}

/// The base letter of `word` as the official `h` computes it: accents stripped (NFD, marks
/// dropped, `đ` to `d`), everything but letters and digits removed, then the first character.
fn base_letter(word: &str) -> Base {
    for c in word.chars() {
        let c = match c {
            'đ' => 'd',
            'Đ' => 'D',
            c => match latin::BASE_LETTERS.binary_search_by_key(&c, |(from, _)| *from) {
                Ok(at) => latin::BASE_LETTERS[at].1,
                Err(_) => c,
            },
        };
        if is_mark(c) || !c.is_alphanumeric() {
            continue;
        }
        return if c.is_ascii_alphanumeric() {
            Base::Letter(c)
        } else {
            Base::Other
        };
    }
    Base::Empty
}

/// Combining marks (`\p{M}` for the scripts a name is likely to have).
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// The initials of a name, as the official `A()` builds them: the base letter of the first word
/// plus that of the last word when there are two or more, upper-cased; `#` when nothing is left.
///
/// `Nguyễn Văn Ánh` is `NA`, `đức` is `D`, a name in another script or only emoji is `#`.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let Some(first) = words.next() else {
        return "#".to_owned();
    };
    let first = match base_letter(first) {
        Base::Letter(c) => Some(c),
        Base::Empty => None,
        Base::Other => return "#".to_owned(),
    };
    let last = match words.next_back().map(base_letter) {
        Some(Base::Letter(c)) => Some(c),
        _ => None,
    };
    let out: String = first
        .into_iter()
        .chain(last)
        .flat_map(char::to_uppercase)
        .collect();
    if out.is_empty() { "#".to_owned() } else { out }
}

// ---- colour ------------------------------------------------------------------------------------

/// Entries of the official palette.
pub const PALETTE_LEN: usize = 9;

/// Which palette entry the id `key` gets: the number made of its last four characters, modulo 9
/// (the official `p()`), where a three-character id uses only its last character (the official
/// code's `slice(length - 4)` quirk). An id that is not a number (only fakes and tests) gets a
/// stable pick from a hash of it instead.
pub fn palette_index(key: &str) -> usize {
    let chars: Vec<char> = key.chars().collect();
    let tail: &[char] = match chars.len() {
        3 => &chars[2..],
        n if n > 4 => &chars[n - 4..],
        _ => &chars,
    };
    let digits: String = tail.iter().collect();
    if digits.chars().all(|c| c.is_ascii_digit()) {
        digits.parse::<usize>().map_or(0, |n| n % PALETTE_LEN)
    } else {
        let hash = key.bytes().fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        usize::try_from(hash).unwrap_or(0) % PALETTE_LEN
    }
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The `--V_Gradient_*` pairs, `(bottom, top)` (`linear-gradient(0deg, a, b)` runs upward).
/// Entry 0 is a little lighter on top in the dark theme; 7 and 8 repeat 0.
pub fn gradient(index: usize, dark: bool) -> (Color32, Color32) {
    let blue = if dark {
        (rgb(0x00_68ff), rgb(0x8f_bfff))
    } else {
        (rgb(0x00_66ff), rgb(0x52_9aff))
    };
    match index % PALETTE_LEN {
        1 => (rgb(0x0f_c3ff), rgb(0x4b_c377)),
        2 => (rgb(0x37_b361), rgb(0x88_d7a3)),
        3 => (rgb(0xeb_5e00), rgb(0xff_c70f)),
        4 => (rgb(0x5a_2db4), rgb(0xa3_85e0)),
        5 => (rgb(0x6f_3fcf), rgb(0x1f_78ff)),
        6 => (rgb(0xda_62ac), rgb(0xfa_b8e0)),
        _ => blue,
    }
}

/// The surfaces the avatar is drawn with (the official `--surface-background-subtle` and
/// friends) in the current theme.
struct Look {
    dark: bool,
    /// The disc behind a loading picture and a placeholder tile.
    subtle: Color32,
    /// The 1 px ring.
    ring: Color32,
    /// The person glyph of a placeholder.
    glyph: Color32,
    /// The count of a counter tile.
    text: Color32,
    /// The ring of a badge: the panel it sits on.
    surface: Color32,
}

impl Look {
    fn of(ui: &Ui) -> Self {
        let dark = ui.visuals().dark_mode;
        let p = theme::palette(ui);
        if dark {
            Self {
                dark,
                subtle: rgb(0x38_404a),
                ring: Color32::from_white_alpha(38),
                glyph: rgb(0x9f_acbc),
                text: rgb(0xdf_e2e7),
                surface: p.surface,
            }
        } else {
            Self {
                dark,
                subtle: rgb(0xeb_ecf0),
                ring: Color32::from_black_alpha(26),
                glyph: rgb(0xaf_b5c1),
                text: rgb(0x08_1b3a),
                surface: p.surface,
            }
        }
    }
}

/// A disc of the gradient `(bottom, top)`: an anti-aliased disc in the middle colour with the
/// gradient mesh just inside its edge.
fn gradient_disc(painter: &Painter, center: Pos2, radius: f32, (bottom, top): (Color32, Color32)) {
    const SEGMENTS: u8 = 48;
    let mid = bottom.lerp_to_gamma(top, 0.5);
    painter.circle_filled(center, radius, mid);
    let inner = (radius - 0.75).max(0.5);
    let at = |y: f32| bottom.lerp_to_gamma(top, ((inner - y) / (2.0 * inner)).clamp(0.0, 1.0));
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, mid);
    for i in 0..SEGMENTS {
        let angle = std::f32::consts::TAU * f32::from(i) / f32::from(SEGMENTS);
        let offset = vec2(angle.cos(), angle.sin()) * inner;
        mesh.colored_vertex(center + offset, at(offset.y));
    }
    for i in 0..SEGMENTS {
        let (a, b) = (1 + u32::from(i), 1 + u32::from((i + 1) % SEGMENTS));
        mesh.add_triangle(0, a, b);
    }
    painter.add(Shape::mesh(mesh));
}

// ---- pictures ----------------------------------------------------------------------------------

/// The CDN host of an avatar carries the size: `s120-…`, `s160-…` or `s240-…` (`-ava-talk.zadn.vn`).
/// Whichever of them the account was handed, the hosts serve all three for the same signed path,
/// so a small avatar can fetch the small one. `px` is the size on screen in physical pixels.
pub fn thumb_url(url: &str, px: f32) -> std::borrow::Cow<'_, str> {
    let Some(rest) = url.strip_prefix("https://s") else {
        return url.into();
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let (num, tail) = rest.split_at(digits);
    if digits == 0 || !matches!(num, "120" | "160" | "240") || !tail.starts_with('-') {
        return url.into();
    }
    let host = tail.split('/').next().unwrap_or_default();
    if !host.contains("ava") || !host.ends_with(".zadn.vn") {
        return url.into();
    }
    let want = if px <= 120.0 {
        "120"
    } else if px <= 160.0 {
        "160"
    } else {
        "240"
    };
    if want == num {
        return url.into();
    }
    format!("https://s{want}{tail}").into()
}

/// Whether `url` is Zalo's stock picture (the official `Ie.d` test: a `/default` path): drawn as
/// initials instead.
pub fn is_default_url(url: &str) -> bool {
    url.is_empty() || url.contains("/default")
}

/// The centred square of a picture of `size`, in texture coordinates.
pub fn square_uv(size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let square = size.x.min(size.y);
    let inset = vec2((size.x - square) / size.x, (size.y - square) / size.y) / 2.0;
    Rect::from_min_max(Pos2::ZERO + inset, Pos2::new(1.0, 1.0) - inset)
}

fn ring(painter: &Painter, look: &Look, center: Pos2, diameter: f32) {
    let width = layout::border_width(diameter);
    painter.circle_stroke(
        center,
        diameter / 2.0 - width / 2.0,
        Stroke::new(width, look.ring),
    );
}

// ---- what to draw ------------------------------------------------------------------------------

/// A person in a group composite: whose picture, and what to show without one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Member<'a> {
    pub name: &'a str,
    /// The user id (the palette key).
    pub key: &'a str,
    pub url: Option<&'a str>,
}

zalo_redact::redacted_debug!(
    struct Member<'a> {}
);

/// One tile of a group composite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot<'a> {
    /// A member with a picture or initials.
    Member(Member<'a>),
    /// A member the client has not looked up: the grey person glyph.
    Unknown,
    /// "N members" (`99+` past 99).
    Counter(u32),
}

/// The official `E()`: which tiles a group of `total` members shows from its `members`.
///
/// More than four members: the first three and a counter of `total`. Up to four: the members
/// padded with unknown ones to `total`; a lone member also gets a counter tile "1". Nothing is
/// drawn for a group whose size is unknown (`total == 0`) and without members.
pub fn group_slots<'a>(members: &'a [TopMember], total: u32) -> Vec<Slot<'a>> {
    let slot = |m: &'a TopMember| {
        Slot::Member(Member {
            name: &m.name,
            key: m.user_id.as_str(),
            url: m.avatar_url.as_deref(),
        })
    };
    let total_usize = total as usize;
    let mut out: Vec<Slot<'a>> = Vec::new();
    if total_usize > 4 {
        out.extend(members.iter().take(3).map(slot));
        while out.len() < 3 {
            out.push(Slot::Unknown);
        }
        out.push(Slot::Counter(total));
        return out;
    }
    out.extend(members.iter().take(4).map(slot));
    while out.len() < total_usize {
        out.push(Slot::Unknown);
    }
    if out.len() == 1 {
        out.push(Slot::Counter(1));
    }
    out
}

#[derive(Clone, Debug)]
enum Kind<'a> {
    Person,
    Group(Vec<Slot<'a>>),
    /// "My Documents".
    Cloud,
}

/// An avatar to draw: [`Avatar::paint`] puts it on screen.
#[derive(Clone)]
pub struct Avatar<'a> {
    name: &'a str,
    key: &'a str,
    url: Option<&'a str>,
    kind: Kind<'a>,
    badge: Option<Badge>,
}

zalo_redact::redacted_debug!(
    struct Avatar<'a> {}
);

impl<'a> Avatar<'a> {
    /// A person: `key` is their user id (it picks the colour), `name` gives the initials.
    pub fn new(name: &'a str, key: &'a str) -> Self {
        Self {
            name,
            key,
            url: None,
            kind: Kind::Person,
            badge: None,
        }
    }

    /// A user of the model: the account itself, or a known profile.
    pub fn user(state: &'a State, user: &'a UserId) -> Self {
        let url = state
            .account()
            .filter(|a| &a.user_id == user)
            .and_then(|a| a.avatar_url.as_deref())
            .or_else(|| state.profile(user).and_then(|p| p.avatar_url.as_deref()));
        Self::new(state.display_name(user), user.as_str()).url(url)
    }

    /// A conversation as the lists draw it: the cloud tile for My Documents, the group's own
    /// picture or a composite of its members, a verified badge for a verified Official Account.
    pub fn conversation(c: &'a Conversation) -> Self {
        let mut avatar = Self::new(&c.name, c.id.as_str()).url(c.avatar_url.as_deref());
        match (c.special, &c.kind) {
            (SpecialChat::MyCloud, _) => avatar.kind = Kind::Cloud,
            (SpecialChat::Official { verified }, _) => {
                avatar.badge = verified.then_some(Badge::Verified);
            }
            (SpecialChat::None, ConversationKind::Group { member_count })
                if c.avatar_url.is_none() =>
            {
                let slots = group_slots(&c.top_members, *member_count);
                if !slots.is_empty() {
                    avatar.kind = Kind::Group(slots);
                }
            }
            _ => {}
        }
        avatar
    }

    #[must_use]
    pub fn url(mut self, url: Option<&'a str>) -> Self {
        self.url = url;
        self
    }

    /// A corner badge (the slot [`paint_badge`] fills), such as a group role's.
    pub fn badge(mut self, badge: Option<Badge>) -> Self {
        self.badge = badge;
        self
    }

    /// Paints the avatar as a `diameter` circle centred on `center`.
    pub fn paint(&self, ui: &Ui, state: &State, center: Pos2, diameter: f32) {
        let rect = Rect::from_center_size(center, Vec2::splat(diameter));
        if !ui.is_rect_visible(rect) {
            return;
        }
        let look = Look::of(ui);
        match &self.kind {
            Kind::Person => paint_person(
                ui,
                state,
                &look,
                (center, diameter),
                (self.name, self.key),
                self.url,
            ),
            Kind::Group(slots) => paint_group(ui, state, &look, center, diameter, slots),
            Kind::Cloud => paint_cloud(ui.painter(), center, diameter),
        }
        if let Some(badge) = self.badge {
            paint_badge(ui, center, diameter, badge);
        }
    }
}

/// Paints the picture at `url` as a `diameter` circle centred on `center`, once it is loaded; its
/// initials without one ([`Avatar::paint`]).
pub fn show(
    ui: &Ui,
    state: &State,
    center: Pos2,
    diameter: f32,
    (name, key): (&str, &str),
    url: Option<&str>,
) {
    Avatar::new(name, key)
        .url(url)
        .paint(ui, state, center, diameter);
}

fn paint_person(
    ui: &Ui,
    state: &State,
    look: &Look,
    (center, diameter): (Pos2, f32),
    (name, key): (&str, &str),
    url: Option<&str>,
) {
    let painter = ui.painter();
    let Some(url) = url.filter(|u| !is_default_url(u)) else {
        paint_initials(painter, look, center, diameter, name, key);
        return;
    };
    let px = diameter * ui.ctx().pixels_per_point();
    let texture = media::texture(ui, state, &thumb_url(url, px));
    if let Some(texture) = texture {
        let rect = Rect::from_center_size(center, Vec2::splat(diameter));
        egui::Image::new(&texture)
            .uv(square_uv(texture.size_vec2()))
            .corner_radius(diameter / 2.0)
            .paint_at(ui, rect);
    } else {
        // Loading, or failed: the official client shows a plain grey disc either way.
        painter.circle_filled(center, diameter / 2.0, look.subtle);
    }
    ring(painter, look, center, diameter);
}

fn paint_initials(
    painter: &Painter,
    look: &Look,
    center: Pos2,
    diameter: f32,
    name: &str,
    key: &str,
) {
    gradient_disc(
        painter,
        center,
        diameter / 2.0,
        gradient(palette_index(key), look.dark),
    );
    painter.text(
        center,
        Align2::CENTER_CENTER,
        initials(name),
        theme::semibold_fixed(layout::initials_font(diameter)),
        Color32::WHITE,
    );
    ring(painter, look, center, diameter);
}

fn paint_group(
    ui: &Ui,
    state: &State,
    look: &Look,
    center: Pos2,
    diameter: f32,
    slots: &[Slot<'_>],
) {
    let origin = center - Vec2::splat(diameter / 2.0);
    let tiles = layout::tiles(slots.len(), diameter);
    for i in layout::paint_order(&tiles) {
        let tile = tiles[i];
        let at = tile.rect.translate(origin.to_vec2());
        let (c, d) = (at.center(), at.width());
        match slots[i] {
            Slot::Member(m) => {
                paint_person(ui, state, look, (c, d), (m.name, m.key), m.url);
            }
            Slot::Unknown => {
                let painter = ui.painter();
                painter.circle_filled(c, d / 2.0, look.subtle);
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    icons::USER,
                    egui::FontId::proportional((d * 0.55).round().max(4.0)),
                    look.glyph,
                );
                ring(painter, look, c, d);
            }
            Slot::Counter(n) => {
                let painter = ui.painter();
                painter.circle_filled(c, d / 2.0, look.subtle);
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    counter_text(n),
                    theme::semibold_fixed((d * 0.46).round().max(4.0)),
                    look.text,
                );
                ring(painter, look, c, d);
            }
        }
    }
}

/// The count of a counter tile: the number, `99+` past 99.
pub fn counter_text(n: u32) -> String {
    if n > 99 {
        "99+".to_owned()
    } else {
        n.to_string()
    }
}

/// "My Documents": a blue-to-cyan disc with a folder and a small cloud over its corner.
fn paint_cloud(painter: &Painter, center: Pos2, diameter: f32) {
    let colors = (rgb(0x1f_6bff), rgb(0x3a_d1f2));
    gradient_disc(painter, center, diameter / 2.0, (colors.1, colors.0));
    painter.text(
        center + vec2(-diameter * 0.04, -diameter * 0.03),
        Align2::CENTER_CENTER,
        icons::FOLDER,
        egui::FontId::proportional((diameter * 0.54).round()),
        Color32::WHITE,
    );
    // The cloud sits on a ring of the disc's colour so it reads over the folder's edge.
    let badge = center + vec2(diameter * 0.17, diameter * 0.15);
    painter.circle_filled(
        badge,
        diameter * 0.19,
        colors.0.lerp_to_gamma(colors.1, 0.35),
    );
    painter.text(
        badge,
        Align2::CENTER_CENTER,
        icons::CLOUD,
        egui::FontId::proportional((diameter * 0.3).round()),
        Color32::WHITE,
    );
}

/// The green of the online dot (`--G60`) in each theme.
fn online_green(dark: bool) -> Color32 {
    if dark { rgb(0x6a_cd8b) } else { rgb(0x37_b361) }
}

/// Paints `badge` in the corner of an avatar of `diameter` centred on `center`.
pub fn paint_badge(ui: &Ui, center: Pos2, diameter: f32, badge: Badge) {
    let look = Look::of(ui);
    let painter = ui.painter();
    let rect = layout::badge_rect(badge, center, diameter);
    let (at, r) = (rect.center(), rect.width() / 2.0);
    match badge {
        Badge::Online => {
            // A 12 px dot with a 1.5 px ring of the surface it sits on.
            painter.circle_filled(at, r, look.surface);
            painter.circle_filled(at, (r - 1.5).max(1.0), online_green(look.dark));
        }
        Badge::Verified => {
            let blue = rgb(0x00_68ff);
            painter.circle_filled(at, r, look.surface);
            painter.circle_filled(at, (r - 1.5).max(1.0), blue);
            painter.text(
                at,
                Align2::CENTER_CENTER,
                icons::CHECK,
                egui::FontId::proportional(((r - 1.5) * 1.4).round().max(4.0)),
                Color32::WHITE,
            );
        }
        Badge::Owner | Badge::Deputy => {
            // The owner's key is gold, the deputy's shield blue; white glyph on the colour.
            let (fill, glyph) = match badge {
                Badge::Owner => (rgb(0xf5_a623), crate::group_admin::glyphs::KEY),
                _ => (rgb(0x00_68ff), crate::group_admin::glyphs::SHIELD),
            };
            painter.circle_filled(at, r, look.surface);
            painter.circle_filled(at, (r - 1.5).max(1.0), fill);
            painter.text(
                at,
                Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(((r - 1.5) * 1.3).round().max(4.0)),
                Color32::WHITE,
            );
        }
    }
}
