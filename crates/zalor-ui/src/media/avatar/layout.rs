//! The geometry of the official avatar: the sizes, the tile layouts of a group composite and
//! the corner badges (docs/ui-avatars.md §1, §5, §6). Pure functions, so tests can check them
//! without a frame.

use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// The sizes of the official `zavatar-*` classes, in points.
pub mod size {
    pub const XXS: f32 = 16.0;
    pub const XS: f32 = 24.0;
    pub const S: f32 = 32.0;
    pub const M: f32 = 40.0;
    pub const L: f32 = 48.0;
    pub const XL: f32 = 56.0;
    pub const XXL: f32 = 72.0;
    pub const XXLL: f32 = 80.0;
}

/// Font size of the initials of an avatar of `diameter` (the `default-alphabet` rules): the
/// official sizes have their own, others get the usual ratio.
pub fn initials_font(diameter: f32) -> f32 {
    const TABLE: [(f32, f32); 8] = [
        (size::XXS, 6.0),
        (size::XS, 8.0),
        (size::S, 12.0),
        (size::M, 14.0),
        (size::L, 18.0),
        (size::XL, 22.0),
        (size::XXL, 28.0),
        (size::XXLL, 28.0),
    ];
    TABLE
        .iter()
        .find(|(d, _)| (d - diameter).abs() < 0.5)
        .map_or_else(|| (diameter * 0.375).round().max(4.0), |(_, f)| *f)
}

/// The width of the ring drawn inside an avatar: 1 px up to 48, 2 px from 56 on.
pub fn border_width(diameter: f32) -> f32 {
    if diameter >= size::XL { 2.0 } else { 1.0 }
}

/// Where tile `i` of an `n`-tile group composite goes in an avatar of `diameter`: its rectangle
/// relative to the avatar's top-left, and its stacking order (higher is in front).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub rect: Rect,
    pub z: u8,
}

/// The tile size of an `n`-tile composite (`zavatar-multi.zavatar-N`): 2/3 of the avatar for
/// two, 7/12 for three, 13/24 for four (32, 28 and 26 px of 48).
fn tile_diameter(n: usize, diameter: f32) -> f32 {
    let ratio = match n {
        0 | 1 => 1.0,
        2 => 2.0 / 3.0,
        3 => 7.0 / 12.0,
        _ => 13.0 / 24.0,
    };
    (diameter * ratio).round()
}

/// The tiles of a composite of `n` slots (at most four are drawn):
///
/// - 1: the one tile fills the avatar;
/// - 2: bottom-left in front, top-right behind;
/// - 3: one centred on top, two below it, left and right;
/// - 4: the four corners.
pub fn tiles(n: usize, diameter: f32) -> Vec<Tile> {
    let n = n.min(4);
    let t = tile_diameter(n, diameter);
    let far = diameter - t;
    let at = |x: f32, y: f32, z: u8| Tile {
        rect: Rect::from_min_size(pos2(x, y), Vec2::splat(t)),
        z,
    };
    match n {
        0 => Vec::new(),
        1 => vec![at(0.0, 0.0, 4)],
        2 => vec![at(0.0, far, 4), at(far, 0.0, 3)],
        3 => vec![
            at(((diameter - t) / 2.0).floor(), 0.0, 4),
            at(0.0, far, 3),
            at(far, far, 2),
        ],
        _ => vec![
            at(0.0, 0.0, 4),
            at(far, 0.0, 3),
            at(0.0, far, 2),
            at(far, far, 2),
        ],
    }
}

/// Indices into [`tiles`] in painting order: behind first, so the front tile ends on top; equal
/// stacking keeps the later one on top (document order).
pub fn paint_order(tiles: &[Tile]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by_key(|&i| (tiles[i].z, i));
    order
}

/// A badge in the corner of an avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    /// The green "active now" dot: 12 px, bottom right.
    Online,
    /// The verified tick of an Official Account: 16 px, bottom right.
    Verified,
    /// A group's owner (the key): 16 px, bottom right.
    Owner,
    /// A group's deputy (the shield): 16 px, bottom right.
    Deputy,
}

/// The square a badge occupies on an avatar of `diameter` centred on `center`: the official
/// `bottom: 0; right: 0` corner of the avatar's box. Small avatars get proportionally smaller
/// badges (a 12 px dot would cover a 16 px avatar).
pub fn badge_rect(badge: Badge, center: Pos2, diameter: f32) -> Rect {
    let (full, max_share) = match badge {
        Badge::Online => (12.0, 0.3),
        Badge::Verified | Badge::Owner | Badge::Deputy => (16.0, 0.4),
    };
    let side = f32::min(full, (diameter * max_share).max(6.0));
    let corner = center + Vec2::splat(diameter / 2.0);
    Rect::from_min_max(corner - vec2(side, side), corner)
}
