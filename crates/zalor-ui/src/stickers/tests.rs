//! The sticker screens at every window size, and what follows the model.

use zalor_model::gif::GifItem;
use zalor_model::my_stickers::{MyStickers, MyStickersCommand, OwnSticker};
use zalor_model::{ClientEvent, Command, State, StickerInfo, StickerPack};

use crate::responsive_tests::{fits_a_finger, signed_in_state};

fn png(shade: u8) -> std::sync::Arc<[u8]> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(64, 48, image::Rgba([shade, 120, 200, 255]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner().into()
}

/// An account with sets, stickers it made, and GIFs kept.
pub(crate) fn with_things() -> State {
    let mut state = signed_in_state();
    let packs: Vec<_> = (1..4)
        .map(|id| StickerPack {
            id,
            name: "A sticker pack with a rather long name".into(),
            icon_url: None,
            total: 8,
        })
        .collect();
    state.apply(ClientEvent::StickerStoreLoaded(packs.clone()));
    state.apply(ClientEvent::StickerPacksLoaded(packs));
    for pack in 1..4 {
        state.apply(ClientEvent::StickersLoaded {
            pack,
            stickers: (0..8)
                .map(|i| StickerInfo {
                    id: pack * 100 + i,
                    cate_id: pack,
                    ..StickerInfo::default()
                })
                .collect(),
        });
    }
    let gif = |id: &str| GifItem {
        id: id.into(),
        ..GifItem::default()
    };
    let mut my = MyStickers {
        gif_favorites: vec![gif("a")],
        gif_recent: vec![gif("b"), gif("c")],
        ..MyStickers::default()
    };
    my.hidden_packs.insert(2);
    my.own = (1..6)
        .map(|id| OwnSticker {
            id,
            width: 64,
            height: 48,
            png: png(40 * u8::try_from(id).unwrap()),
        })
        .collect();
    state.apply(ClientEvent::MyStickersLoaded(Box::new(my)));
    state
}

#[test]
fn own_stickers_and_hidden_sets_fit_a_finger() {
    let state = with_things();
    let mut store = crate::sticker_store_dialog::StickerStoreDialog::default();
    store.show_own_packs();
    fits_a_finger("own sticker sets", |ui| {
        store.show(ui.ctx(), &state);
    });
    store.show_made();
    fits_a_finger("own stickers", |ui| {
        store.show(ui.ctx(), &state);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_sticker_maker_fits_a_finger() {
    let mut empty = crate::sticker_maker::Maker::default();
    fits_a_finger("sticker maker, no picture", |ui| {
        empty.show(ui.ctx());
    });
    let picture = image::RgbaImage::from_pixel(400, 300, image::Rgba([10, 200, 90, 255]));
    let mut maker = crate::sticker_maker::Maker::with_image(picture);
    fits_a_finger("sticker maker", |ui| {
        maker.show(ui.ctx());
    });
}

#[test]
fn what_is_kept_is_asked_for_once_and_sets_the_pause() {
    let ctx = egui::Context::default();
    let mut state = signed_in_state();
    let load = Command::MyStickers(MyStickersCommand::Load);
    // Nothing on screen needs it.
    assert!(crate::sticker_view::after_frame(&ctx, &mut state).is_empty());
    crate::sticker_view::want_kept(&ctx);
    assert_eq!(
        crate::sticker_view::after_frame(&ctx, &mut state),
        std::slice::from_ref(&load)
    );
    crate::sticker_view::want_kept(&ctx);
    assert!(crate::sticker_view::after_frame(&ctx, &mut state).is_empty());
    // Nothing chosen: "reduce motion" decides.
    assert!(!crate::gif_anim::paused(&ctx));
    crate::look::set_access(&ctx, false, true);
    assert!(crate::gif_anim::paused(&ctx));
    // The person's own choice wins.
    state.apply(ClientEvent::MyStickersLoaded(Box::new(MyStickers {
        pause_motion: Some(false),
        ..MyStickers::default()
    })));
    crate::sticker_view::after_frame(&ctx, &mut state);
    assert!(!crate::gif_anim::paused(&ctx));
}

#[test]
fn the_dialog_closes_when_the_account_changes() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut dialog = crate::sticker_store_dialog::StickerStoreDialog::default();
    let mut closed = |state: &State| {
        let mut closed = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            closed = dialog.show(ui.ctx(), state).closed;
        });
        out.textures_delta.clear();
        closed
    };
    let mine = signed_in_state();
    assert!(!closed(&mine));
    let mut other = State::new();
    other.apply(ClientEvent::LoggedIn(zalor_model::Account {
        user_id: zalor_model::UserId::new("another"),
        display_name: "B".into(),
        phone: None,
        avatar_url: None,
    }));
    assert!(closed(&other));
}

/// Sixty moving stickers ask for no further frames while paused or in a window not shown.
#[test]
fn still_stickers_redraw_nothing() {
    let state = signed_in_state();
    let sticker = StickerInfo {
        id: 1,
        sprite_url: Some("https://cdn.test/s.png".into()),
        total_frames: 8,
        interval_ms: 100,
        ..StickerInfo::default()
    };
    let delay = |paused: bool, visible: bool| {
        let ctx = egui::Context::default();
        crate::gif_anim::set_pause(&ctx, Some(paused));
        let mut delay = std::time::Duration::ZERO;
        for _ in 0..3 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            };
            let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.minimized = Some(!visible);
            viewport.occluded = Some(!visible);
            let mut out = ctx.run_ui(raw, |ui| {
                for i in 0..60u16 {
                    let at = egui::pos2(f32::from(i % 10) * 90.0, f32::from(i / 10) * 90.0);
                    let rect = egui::Rect::from_min_size(at, egui::vec2(80.0, 80.0));
                    let id = egui::Id::unique("sticker").with(i);
                    let play = crate::sticker_view::Play::Auto;
                    crate::sticker_view::paint(ui, &state, rect, &sticker, id, play, false);
                }
            });
            out.textures_delta.clear();
            delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        delay
    };
    assert_eq!(delay(true, true), std::time::Duration::MAX);
    assert_eq!(delay(false, false), std::time::Duration::MAX);
}
