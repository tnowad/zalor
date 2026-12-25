#![allow(clippy::float_cmp, reason = "sizes and offsets are exact small floats")]

use std::time::{Duration, Instant};

use egui::{Context, Pos2, Rect, Shape, Ui, pos2, vec2};
use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, SpecialChat, State,
    TopMember, UserId,
};

use super::layout::{Badge, badge_rect, border_width, initials_font, paint_order, tiles};
use super::*;

// ---- initials ----------------------------------------------------------------------------------

/// Vectors computed by running the bundle's `A()` (module `YfZ7`) with node on these inputs.
#[test]
fn initials_match_the_official_function() {
    let vectors = [
        ("Nguyễn Văn Ánh", "NA"),
        ("đức", "D"),
        ("", "#"),
        ("  ", "#"),
        ("Lan", "L"),
        ("  Trần   Thị  Bích Ngọc ", "TN"),
        ("😀 Lan", "L"),
        ("😀", "#"),
        ("Đặng Quốc", "DQ"),
        ("李小龍", "#"),
        ("john smith", "JS"),
        ("JOHN o'neil", "JO"),
        ("Ａlice", "#"),
        ("12 34", "13"),
        ("Ánh", "A"),
        ("Nhóm học tập 2024", "N2"),
        ("- x", "X"),
        ("ñandú Pérez", "NP"),
        ("Ǆ", "#"),
        ("a\u{301}b c", "AC"),
        ("Hà Nội", "HN"),
        ("trần ✨", "T"),
        ("x y z", "XZ"),
        ("Åsa Öberg", "AO"),
        ("ß", "#"),
        ("İstanbul Ünal", "IU"),
        ("  é", "E"),
        ("Lê Văn Đức", "LD"),
        ("Phạm Thị Hồng Ánh", "PA"),
        ("Trần", "T"),
        ("Ngô Bảo Châu", "NC"),
        ("ĐỖ", "D"),
        ("O’Neil", "O"),
        ("Mary-Jane Watson", "MW"),
        ("nguyễn  văn", "NV"),
        ("1", "1"),
        ("#hash", "H"),
        ("(Lan) Hoa", "LH"),
        ("Æther", "#"),
        ("Øre Åsa", "#"),
        ("Łukasz Ñ", "#"),
        ("Ω ω", "#"),
        ("Привет Мир", "#"),
        ("日本 語", "#"),
        ("ñ", "N"),
        ("Ơ Ư", "OU"),
    ];
    for (name, expected) in vectors {
        assert_eq!(initials(name), expected, "{name:?}");
    }
}

#[test]
fn single_word_and_emoji_names() {
    assert_eq!(initials("Lan"), "L", "one word: one letter");
    assert_eq!(initials("😀 😀"), "#", "only emoji");
    assert_eq!(
        initials("😀 Ngọc Lan"),
        "L",
        "an emoji first word drops out"
    );
}

#[test]
fn every_accented_vietnamese_letter_has_a_base() {
    let vowels = "aăâeêioôơuưy";
    for v in vowels.chars() {
        for mark in ['\u{0300}', '\u{0301}', '\u{0303}', '\u{0309}', '\u{0323}'] {
            let word: String = [v, mark].iter().collect();
            let expected = {
                let base = match v {
                    'ă' | 'â' => 'a',
                    'ê' => 'e',
                    'ô' | 'ơ' => 'o',
                    'ư' => 'u',
                    c => c,
                };
                base.to_ascii_uppercase().to_string()
            };
            assert_eq!(initials(&word), expected, "{word:?}");
        }
    }
}

// ---- colour ------------------------------------------------------------------------------------

/// The palette names in the order of the official array `o.f`.
const NAMES: [&str; PALETTE_LEN] = [
    "B55B30",
    "SKB55GR55",
    "GR60GR40",
    "OR60Y55",
    "PU60B40",
    "PU55B50",
    "PK55PK25",
    "B55B30",
    "B55B30",
];

fn name_of(key: &str) -> &'static str {
    NAMES[palette_index(key)]
}

/// Vectors computed by running the bundle's `p()` with node (`Number(id.slice(length - 4)) % 9`).
#[test]
fn palette_pick_matches_the_official_function() {
    let vectors = [
        ("1234567890123456789", "OR60Y55"),
        ("0", "B55B30"),
        ("12", "OR60Y55"),
        ("9", "B55B30"),
        ("8765", "B55B30"),
        ("1000", "SKB55GR55"),
        ("", "B55B30"),
        ("00018", "B55B30"),
        ("123456789012345678", "B55B30"),
        ("4567", "PU60B40"),
        ("999", "B55B30"),
        ("90", "B55B30"),
        ("42", "PK55PK25"),
        // Three characters: the official slice(length - 4) takes only the last one.
        ("123", "OR60Y55"),
        ("456", "PK55PK25"),
        ("786", "PK55PK25"),
        ("7", "B55B30"),
        ("0007", "B55B30"),
        ("10", "SKB55GR55"),
        ("100", "B55B30"),
        ("10000", "B55B30"),
        ("123456", "B55B30"),
        ("1234567", "PU60B40"),
        ("98765", "B55B30"),
        ("0018", "B55B30"),
        ("9007199254740993", "OR60Y55"),
        ("3199274719278500321", "PK55PK25"),
        ("4005", "B55B30"),
        ("4006", "SKB55GR55"),
        ("4007", "GR60GR40"),
        ("4008", "OR60Y55"),
        ("4009", "PU60B40"),
        ("4010", "PU55B50"),
        ("4011", "PK55PK25"),
        ("4012", "B55B30"),
    ];
    for (id, expected) in vectors {
        assert_eq!(name_of(id), expected, "{id:?}");
    }
}

#[test]
fn ids_that_are_not_numbers_still_get_a_stable_colour() {
    assert_eq!(palette_index("abcd"), palette_index("abcd"));
    assert!(palette_index("x1") < PALETTE_LEN);
    assert!(palette_index("g:abc") < PALETTE_LEN);
}

#[test]
fn gradients_run_from_the_bottom_colour_to_the_top_one() {
    let (bottom, top) = gradient(3, false);
    assert_eq!(bottom, Color32::from_rgb(0xeb, 0x5e, 0x00));
    assert_eq!(top, Color32::from_rgb(0xff, 0xc7, 0x0f));
    // Only the first entry differs between the themes.
    assert_ne!(gradient(0, false), gradient(0, true));
    assert_eq!(gradient(3, false), gradient(3, true));
    assert_eq!(gradient(7, false), gradient(0, false));
    assert_eq!(gradient(8, true), gradient(0, true));
}

// ---- sizes and fonts ---------------------------------------------------------------------------

#[test]
fn official_sizes_have_their_own_initials_font() {
    let fonts: Vec<f32> = [16.0, 24.0, 32.0, 40.0, 48.0, 56.0, 72.0, 80.0]
        .into_iter()
        .map(initials_font)
        .collect();
    assert_eq!(fonts, [6.0, 8.0, 12.0, 14.0, 18.0, 22.0, 28.0, 28.0]);
    assert_eq!(initials_font(36.0), 14.0, "others: 3/8 of the size");
    assert_eq!(border_width(48.0), 1.0);
    assert_eq!(border_width(56.0), 2.0);
}

// ---- composite layout --------------------------------------------------------------------------

fn rect(x: f32, y: f32, side: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(side, side))
}

#[test]
fn composite_layouts_of_one_to_four_tiles() {
    assert!(tiles(0, 48.0).is_empty());
    let one = tiles(1, 48.0);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].rect, rect(0.0, 0.0, 48.0));

    // Two: 32 px tiles, the first bottom left and in front, the second top right.
    let two = tiles(2, 48.0);
    assert_eq!(two[0].rect, rect(0.0, 16.0, 32.0));
    assert_eq!(two[1].rect, rect(16.0, 0.0, 32.0));
    assert!(two[0].z > two[1].z);

    // Three: 28 px, one centred on top, two below.
    let three = tiles(3, 48.0);
    assert_eq!(three[0].rect, rect(10.0, 0.0, 28.0));
    assert_eq!(three[1].rect, rect(0.0, 20.0, 28.0));
    assert_eq!(three[2].rect, rect(20.0, 20.0, 28.0));

    // Four: 26 px in the corners.
    let four = tiles(4, 48.0);
    assert_eq!(four[0].rect, rect(0.0, 0.0, 26.0));
    assert_eq!(four[1].rect, rect(22.0, 0.0, 26.0));
    assert_eq!(four[2].rect, rect(0.0, 22.0, 26.0));
    assert_eq!(four[3].rect, rect(22.0, 22.0, 26.0));
}

#[test]
fn many_slots_draw_four_tiles() {
    assert_eq!(tiles(9, 48.0), tiles(4, 48.0));
}

#[test]
fn tiles_scale_with_the_avatar_and_stay_inside_it() {
    for d in [16.0, 24.0, 32.0, 40.0, 48.0, 56.0, 72.0, 96.0] {
        let bounds = rect(0.0, 0.0, d);
        for n in 1..=4 {
            for t in tiles(n, d) {
                assert!(
                    bounds.contains_rect(t.rect),
                    "{n} tiles at {d}: {:?}",
                    t.rect
                );
            }
        }
    }
    // 40 px: 26, 22 and 22 px tiles as the official CSS has them.
    assert_eq!(tiles(2, 40.0)[0].rect.width(), 27.0);
    assert_eq!(tiles(3, 40.0)[0].rect.width(), 23.0);
    assert_eq!(tiles(4, 40.0)[0].rect.width(), 22.0);
}

#[test]
fn the_first_tile_is_painted_last() {
    // Four tiles: the last two share a level, document order decides; the first is in front.
    let t = tiles(4, 48.0);
    assert_eq!(paint_order(&t), [2, 3, 1, 0]);
    let t = tiles(2, 48.0);
    assert_eq!(paint_order(&t), [1, 0]);
}

fn top(id: &str, name: &str, url: Option<&str>) -> TopMember {
    TopMember {
        user_id: UserId::new(id),
        name: name.into(),
        avatar_url: url.map(str::to_owned),
    }
}

#[test]
fn slots_follow_the_official_rules() {
    let members: Vec<TopMember> = (1..=6).map(|i| top(&i.to_string(), "n", None)).collect();
    // More than four: three members and the count.
    let many = group_slots(&members, 9);
    assert_eq!(many.len(), 4);
    assert_eq!(many[3], Slot::Counter(9));
    // Five is already "more than four".
    assert_eq!(group_slots(&members, 5).len(), 4);
    // Four: all four, no counter.
    let four = group_slots(&members, 4);
    assert_eq!(four.len(), 4);
    assert!(four.iter().all(|s| matches!(s, Slot::Member(_))));
    // Three members of three; unknown ones pad up to the total.
    assert_eq!(group_slots(&members[..3], 3).len(), 3);
    let padded = group_slots(&members[..1], 3);
    assert_eq!(padded.len(), 3);
    assert_eq!(padded[1], Slot::Unknown);
    // Big group, few members known: placeholders then the count.
    let few = group_slots(&members[..1], 12);
    assert_eq!(
        few.iter().filter(|s| **s == Slot::Unknown).count(),
        2,
        "{few:?}"
    );
    assert_eq!(few[3], Slot::Counter(12));
    // Two members: two tiles. One: the member and a "1" counter. Unknown size: nothing.
    assert_eq!(group_slots(&members[..2], 2).len(), 2);
    assert_eq!(
        group_slots(&members[..1], 1)[1],
        Slot::Counter(1),
        "a lone member gets a counter"
    );
    assert!(group_slots(&[], 0).is_empty());
}

#[test]
fn counters_cap_at_99() {
    assert_eq!(counter_text(7), "7");
    assert_eq!(counter_text(99), "99");
    assert_eq!(counter_text(100), "99+");
    assert_eq!(counter_text(1500), "99+");
}

// ---- badges ------------------------------------------------------------------------------------

#[test]
fn badges_sit_in_the_bottom_right_corner() {
    let center = pos2(100.0, 100.0);
    // 48 px avatar: corner (124, 124). A 12 px dot and a 16 px tick end there.
    let dot = badge_rect(Badge::Online, center, 48.0);
    assert_eq!(
        dot,
        Rect::from_min_max(pos2(112.0, 112.0), pos2(124.0, 124.0))
    );
    let tick = badge_rect(Badge::Verified, center, 48.0);
    assert_eq!(
        tick,
        Rect::from_min_max(pos2(108.0, 108.0), pos2(124.0, 124.0))
    );
    // Small avatars get small badges, never below 6 px.
    let small = badge_rect(Badge::Online, center, 16.0);
    assert_eq!(small.max, pos2(108.0, 108.0));
    assert!(small.width() <= 6.0 && small.width() >= 4.8 - 1e-3);
    // The badge is inside the avatar's box.
    let bounds = Rect::from_center_size(center, vec2(48.0, 48.0));
    assert!(bounds.contains_rect(dot) && bounds.contains_rect(tick));
}

// ---- picture variants --------------------------------------------------------------------------

#[test]
fn the_cdn_size_variant_follows_the_pixels_on_screen() {
    let url = "https://s160-26-ava-talk.zadn.vn/2/abc.jpg?key=k&time=1";
    let at = |px: f32| thumb_url(url, px).into_owned();
    assert_eq!(
        at(48.0),
        "https://s120-26-ava-talk.zadn.vn/2/abc.jpg?key=k&time=1"
    );
    assert_eq!(at(120.0), at(16.0));
    assert_eq!(at(150.0), url);
    assert_eq!(
        at(192.0),
        "https://s240-26-ava-talk.zadn.vn/2/abc.jpg?key=k&time=1"
    );
    // Already the right one, or not an avatar host: untouched.
    let small = "https://s120-ava-talk.zadn.vn/x.jpg";
    assert_eq!(thumb_url(small, 48.0), small);
    for other in [
        "https://f64-zpg-r.zdn.vn/jpg/a/b.jpg",
        "https://s999-ava-talk.zadn.vn/x.jpg",
        "https://example.com/s160-ava.jpg",
        "https://s160.example.com/x.jpg",
        "not a url",
        "",
    ] {
        assert_eq!(thumb_url(other, 48.0), other);
    }
}

#[test]
fn zalos_stock_picture_is_drawn_as_initials() {
    assert!(is_default_url(""));
    assert!(is_default_url("https://s120-ava-talk.zadn.vn/default"));
    assert!(!is_default_url("https://s120-ava-talk.zadn.vn/2/abc.jpg"));
}

// ---- headless renders --------------------------------------------------------------------------

fn setup() -> Context {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    theme::apply(&ctx);
    ctx
}

fn signed_in() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

#[derive(Default)]
struct Painted {
    texts: Vec<String>,
    circles: usize,
    meshes: usize,
    pictures: usize,
}

fn walk(shape: &Shape, out: &mut Painted) {
    match shape {
        Shape::Circle(_) => out.circles += 1,
        Shape::Text(t) => out.texts.push(t.galley.text().to_owned()),
        Shape::Mesh(m) => {
            out.meshes += 1;
            if m.texture_id != egui::TextureId::default() {
                out.pictures += 1;
            }
        }
        Shape::Rect(r) if r.fill_texture_id() != egui::TextureId::default() => out.pictures += 1,
        Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
        _ => {}
    }
}

/// One frame of `f` in the theme: what it painted.
fn render(ctx: &Context, dark: bool, mut f: impl FnMut(&Ui)) -> Painted {
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| f(ui));
    out.textures_delta.clear();
    let mut painted = Painted::default();
    for s in &out.shapes {
        walk(&s.shape, &mut painted);
    }
    painted
}

/// The places an avatar is drawn and the official size class of each (docs/ui-avatars.md §1).
const CONTEXTS: [(&str, f32); 12] = [
    ("chat list", size::L),
    ("header", size::L),
    ("header, compact", size::M),
    ("message log", size::M),
    ("seen by", size::XXS),
    ("reactions dialog", size::M),
    ("info panel", size::XL),
    ("contacts", size::L),
    ("mentions", size::S),
    ("new group picker", size::M),
    ("call screen", size::XXL),
    ("account dialog and rail", size::M),
];

#[test]
fn every_context_renders_initials_in_both_themes() {
    let ctx = setup();
    let state = signed_in();
    for dark in [false, true] {
        for (name, d) in CONTEXTS {
            let painted = render(&ctx, dark, |ui| {
                show(
                    ui,
                    &state,
                    pos2(60.0, 60.0),
                    d,
                    ("Nguyễn Văn Ánh", "4007"),
                    None,
                );
            });
            assert_eq!(painted.texts, ["NA"], "{name}");
            assert!(painted.meshes >= 1, "{name}: the gradient");
        }
    }
}

#[test]
fn stock_pictures_and_empty_names_render_initials_too() {
    let ctx = setup();
    let state = signed_in();
    let painted = render(&ctx, false, |ui| {
        show(
            ui,
            &state,
            pos2(60.0, 60.0),
            48.0,
            ("", "42"),
            Some("https://s120-ava-talk.zadn.vn/default"),
        );
    });
    assert_eq!(painted.texts, ["#"]);
}

fn conversation_with(members: Vec<TopMember>, count: u32) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new("g:7"),
        ConversationKind::Group {
            member_count: count,
        },
        "Team",
    );
    c.top_members = members;
    c
}

#[test]
fn group_composites_render_one_tile_per_slot() {
    let ctx = setup();
    let state = signed_in();
    let people = ["Ann Lee", "Bình Trần", "Chi Võ", "Dũng Lê", "Em Hà"];
    let members: Vec<TopMember> = people
        .iter()
        .enumerate()
        .map(|(i, n)| top(&format!("100{i}"), n, None))
        .collect();
    for (known, total, texts) in [
        (2, 2, vec!["AL", "BT"]),
        (3, 3, vec!["AL", "BT", "CV"]),
        (4, 4, vec!["AL", "BT", "CV", "DL"]),
        (5, 25, vec!["AL", "BT", "CV", "25"]),
        (0, 150, vec!["99+"]),
    ] {
        let c = conversation_with(members[..known].to_vec(), total);
        let painted = render(&ctx, false, |ui| {
            Avatar::conversation(&c).paint(ui, &state, pos2(60.0, 60.0), 48.0);
        });
        let mut got = painted.texts.clone();
        got.retain(|t| t != "\u{E4C2}");
        got.sort();
        let mut want: Vec<String> = texts.iter().map(|s| (*s).to_owned()).collect();
        want.sort();
        assert_eq!(got, want, "{known} known of {total}");
    }
    // Unknown members draw the person glyph.
    let c = conversation_with(Vec::new(), 3);
    let painted = render(&ctx, true, |ui| {
        Avatar::conversation(&c).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, [icons::USER; 3]);
    // A group whose size is unknown falls back to the one disc with initials.
    let c = conversation_with(Vec::new(), 0);
    let painted = render(&ctx, false, |ui| {
        Avatar::conversation(&c).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, ["T"]);
}

#[test]
fn a_group_with_a_picture_never_draws_a_composite() {
    let ctx = setup();
    let state = signed_in();
    let mut c = conversation_with(vec![top("1", "Ann", None)], 3);
    c.avatar_url = Some("https://s120-ava-talk.zadn.vn/default".into());
    let painted = render(&ctx, false, |ui| {
        Avatar::conversation(&c).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, ["T"]);
}

#[test]
fn my_documents_and_official_accounts() {
    let ctx = setup();
    let state = signed_in();
    let mut cloud = Conversation::new(
        ConvId::new("u:me"),
        ConversationKind::Direct {
            peer: UserId::new("me"),
        },
        "My Documents",
    );
    cloud.special = SpecialChat::MyCloud;
    let painted = render(&ctx, false, |ui| {
        Avatar::conversation(&cloud).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, [icons::FOLDER, icons::CLOUD]);

    let mut oa = Conversation::new(
        ConvId::new("u:5"),
        ConversationKind::Direct {
            peer: UserId::new("5"),
        },
        "Shop",
    );
    oa.special = SpecialChat::Official { verified: true };
    let painted = render(&ctx, false, |ui| {
        Avatar::conversation(&oa).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, ["S", icons::CHECK]);
    oa.special = SpecialChat::Official { verified: false };
    let painted = render(&ctx, false, |ui| {
        Avatar::conversation(&oa).paint(ui, &state, pos2(60.0, 60.0), 48.0);
    });
    assert_eq!(painted.texts, ["S"]);
}

#[test]
fn the_online_dot_is_a_ring_and_a_disc() {
    let ctx = setup();
    let state = signed_in();
    let plain = render(&ctx, false, |ui| {
        show(ui, &state, pos2(60.0, 60.0), 48.0, ("A", "1"), None);
    });
    let dotted = render(&ctx, false, |ui| {
        show(ui, &state, pos2(60.0, 60.0), 48.0, ("A", "1"), None);
        paint_badge(ui, pos2(60.0, 60.0), 48.0, Badge::Online);
    });
    assert_eq!(dotted.circles, plain.circles + 2);
}

fn png(side: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(side, side, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// Runs frames of `f`, collecting the fetch commands, until `done` holds for what was painted.
fn frames(
    ctx: &Context,
    state: &mut State,
    mut f: impl FnMut(&Ui, &State),
    done: impl Fn(&Painted) -> bool,
) -> (Painted, Vec<Command>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut commands = Vec::new();
    loop {
        let painted = render(ctx, false, |ui| f(ui, state));
        commands.extend(media::after_frame(ctx, state));
        if done(&painted) || Instant::now() > deadline {
            return (painted, commands);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn pictures_are_fetched_at_the_fitting_size_and_drawn_once_loaded() {
    let ctx = setup();
    let mut state = signed_in();
    let url = "https://s160-26-ava-talk.zadn.vn/2/abc.jpg?key=k&time=1";
    let small = "https://s120-26-ava-talk.zadn.vn/2/abc.jpg?key=k&time=1";
    let (painted, commands) = frames(
        &ctx,
        &mut state,
        |ui, s| show(ui, s, pos2(60.0, 60.0), 48.0, ("Ann", "9"), Some(url)),
        |_| true,
    );
    // Loading: a grey disc, no initials, and only the small variant is asked for.
    assert!(painted.texts.is_empty());
    assert_eq!(commands, vec![Command::FetchMedia { url: small.into() }]);
    state.apply(ClientEvent::MediaLoaded {
        url: small.into(),
        bytes: png(8),
    });
    let (painted, commands) = frames(
        &ctx,
        &mut state,
        |ui, s| show(ui, s, pos2(60.0, 60.0), 48.0, ("Ann", "9"), Some(url)),
        |p| p.pictures > 0,
    );
    assert!(painted.pictures > 0, "the picture was drawn");
    assert!(painted.texts.is_empty());
    assert!(commands.is_empty());
}

#[test]
fn a_failed_picture_stays_a_grey_disc() {
    let ctx = setup();
    let mut state = signed_in();
    let url = "https://example.com/a.jpg";
    let _ = frames(
        &ctx,
        &mut state,
        |ui, s| show(ui, s, pos2(60.0, 60.0), 40.0, ("Ann", "9"), Some(url)),
        |_| true,
    );
    state.apply(ClientEvent::MediaFailed {
        url: url.into(),
        reason: "HTTP 404".into(),
    });
    let (painted, commands) = frames(
        &ctx,
        &mut state,
        |ui, s| show(ui, s, pos2(60.0, 60.0), 40.0, ("Ann", "9"), Some(url)),
        |_| true,
    );
    assert!(painted.texts.is_empty() && painted.pictures == 0);
    assert!(commands.is_empty(), "not asked for again");
}

#[test]
fn composite_members_load_their_own_pictures() {
    let ctx = setup();
    let mut state = signed_in();
    let c = conversation_with(
        vec![
            top("1", "Ann", Some("https://s160-ava-talk.zadn.vn/1.jpg")),
            top("2", "Bo", Some("https://s160-ava-talk.zadn.vn/2.jpg")),
        ],
        2,
    );
    let (_, commands) = frames(
        &ctx,
        &mut state,
        |ui, s| Avatar::conversation(&c).paint(ui, s, pos2(60.0, 60.0), 48.0),
        |_| true,
    );
    let mut asked: Vec<String> = commands
        .into_iter()
        .map(|c| match c {
            Command::FetchMedia { url } => url,
            other => panic!("{other:?}"),
        })
        .collect();
    asked.sort();
    assert_eq!(
        asked,
        [
            "https://s120-ava-talk.zadn.vn/1.jpg",
            "https://s120-ava-talk.zadn.vn/2.jpg"
        ]
    );
}

#[test]
fn off_screen_avatars_fetch_nothing() {
    let ctx = setup();
    let mut state = signed_in();
    let (_, commands) = frames(
        &ctx,
        &mut state,
        |ui, s| {
            show(
                ui,
                s,
                Pos2::new(60.0, 100_000.0),
                48.0,
                ("Ann", "9"),
                Some("https://s160-ava-talk.zadn.vn/x.jpg"),
            );
        },
        |_| true,
    );
    assert!(commands.is_empty());
}

#[test]
fn a_user_of_the_model_gets_their_profile_picture() {
    let mut state = signed_in();
    state.apply(ClientEvent::ProfilesLoaded(vec![zalor_model::Profile {
        user_id: UserId::new("42"),
        display_name: "Lan Anh".into(),
        avatar_url: Some("https://s120-ava-talk.zadn.vn/l.jpg".into()),
    }]));
    let user = UserId::new("42");
    let avatar = Avatar::user(&state, &user);
    assert_eq!(avatar.name, "Lan Anh");
    assert_eq!(avatar.key, "42");
    assert_eq!(avatar.url, Some("https://s120-ava-talk.zadn.vn/l.jpg"));
    let stranger = UserId::new("77");
    assert_eq!(Avatar::user(&state, &stranger).url, None);
}
