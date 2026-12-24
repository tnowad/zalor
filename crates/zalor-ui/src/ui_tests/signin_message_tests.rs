//! The messages about a sign-in that cannot be used, or keys that cannot be opened, at every
//! tested size: each says that nothing was deleted or what to do, so none of it may be cut off.

use std::sync::mpsc;

use egui::{Rect, vec2};
use zalor_model::{ClientEvent, SyncPhase, SyncStatus};

use crate::i18n::{Lang, t, tf, with_lang};
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::responsive_tests::{signed_in_model, signed_in_state};

const SIZES: [(f32, f32); 5] = [
    (320.0, 568.0),
    (360.0, 800.0),
    (800.0, 360.0),
    (768.0, 1024.0),
    (1280.0, 800.0),
];

/// The painted text that starts like `want`: whether it was cut short, and where it is.
fn painted(output: &egui::FullOutput, want: &str) -> Option<(bool, Rect)> {
    fn walk(shape: &egui::Shape, want: &str) -> Option<(bool, Rect)> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some((t.galley.elided, t.galley.rect.translate(t.pos.to_vec2())))
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
            _ => None,
        }
    }
    output.shapes.iter().find_map(|s| walk(&s.shape, want))
}

/// Draws `model` at every size and checks that `want` is painted whole, inside the window.
fn shown_whole(model: &SharedModel, want: &str) {
    for (width, height) in SIZES {
        let mut bench = Bench::new(model.clone(), vec2(width, height));
        crate::input_mode::set(&bench.ctx, crate::input_mode::InputMode::Touch);
        let mut output = None;
        for _ in 0..6 {
            output = Some(bench.run(Vec::new()).0);
        }
        let output = output.expect("a frame");
        let (elided, at) = painted(&output, want)
            .unwrap_or_else(|| panic!("{width}x{height}: {want:?} is not painted"));
        assert!(!elided, "{width}x{height}: {want:?} is cut short");
        let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height));
        assert!(
            window.expand(0.5).contains_rect(at),
            "{width}x{height}: {want:?} at {at:?} is off the window"
        );
    }
}

#[test]
fn why_a_saved_sign_in_was_not_used_is_shown_whole() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            let error = "API error -216: the session is no longer valid";
            let messages = [
                t("session.unreadable").to_owned(),
                t("session.unreadable_phone").to_owned(),
                tf("session.rejected", &[("error", error)]),
                tf("session.rejected_phone", &[("error", error)]),
            ];
            for message in messages {
                let (tx, _commands) = mpsc::channel();
                let model = SharedModel::new(
                    Box::new(tx),
                    &ModelOptions {
                        auto_start_login: false,
                        ..ModelOptions::default()
                    },
                );
                model.lock().apply(ClientEvent::SessionUnavailable {
                    reason: Some(message.clone()),
                });
                shown_whole(&model, &message);
            }
        });
    }
}

#[test]
fn why_the_sync_key_could_not_be_opened_is_shown_whole() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            let message = t("sync.key_failed_phone").to_owned();
            let (model, _commands) = signed_in_model();
            model.lock().apply(ClientEvent::SyncProgress(SyncStatus {
                phase: SyncPhase::Failed,
                text: message.clone(),
            }));
            shown_whole(&model, &message);
        });
    }
}

/// The notice over a chat whose keys cannot be opened wraps as far as it needs.
#[test]
fn why_the_keys_could_not_be_opened_is_shown_whole() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            let key = "e2ee.store_locked_phone";
            let conv = zalor_model::ConvId::new("friend");
            let mut state = signed_in_state();
            state.apply(ClientEvent::E2eeStatus {
                conv: conv.clone(),
                status: Some(zalor_model::E2eeStatus::NotReady(key.into())),
            });
            for (width, height) in SIZES {
                let ctx = egui::Context::default();
                crate::fonts::install(&ctx);
                crate::theme::apply(&ctx);
                let mut output = None;
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, height),
                        )),
                        ..Default::default()
                    };
                    let mut next = ctx.run_ui(input, |ui| {
                        crate::e2ee::notice(ui, &state, &conv);
                    });
                    next.textures_delta.clear();
                    output = Some(next);
                }
                let (elided, at) = painted(&output.expect("a frame"), t(key))
                    .unwrap_or_else(|| panic!("{width}x{height}: the notice is not painted"));
                assert!(!elided, "{width}x{height}: cut short");
                assert!(
                    at.min.x >= 0.0 && at.max.x <= width + 0.5 && at.max.y <= height + 0.5,
                    "{width}x{height}: {at:?} is off the window"
                );
            }
        });
    }
}
