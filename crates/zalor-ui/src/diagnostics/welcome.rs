//! The first start's welcome, the crash offer and the quiet "What's new" line.
//!
//! All of them need the diagnostics folder for their marks, so none shows without it.

use std::sync::OnceLock;

use egui::{RichText, Ui};
use zalor_model::State;

use super::{crash, read, save};
use crate::components::button::Button;
use crate::i18n::{Lang, t};
use crate::theme;
use crate::tokens::{pad, space, text};

const WELCOMED: &str = "welcome-seen";
const SEEN_VERSION: &str = "seen-version";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");
/// Lines of the change log shown.
const LINES: usize = 200;

/// The newest section of the change log, one entry per line, without the link targets.
pub(crate) fn latest_changes() -> Vec<String> {
    section(CHANGELOG)
}

pub(crate) fn section(log: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    for line in log.lines() {
        if line.starts_with("## ") {
            // An empty "Unreleased" is passed over.
            if inside && !out.is_empty() {
                break;
            }
            inside = true;
            continue;
        }
        if !inside || line.trim().is_empty() || out.len() >= LINES {
            continue;
        }
        match out.last_mut() {
            Some(last) if line.starts_with("  ") => {
                last.push(' ');
                last.push_str(line.trim());
            }
            _ => out.push(line.replace('`', "")),
        }
    }
    out
}

/// What the window keeps between frames.
#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent notices")]
pub(crate) struct Notices {
    loaded: bool,
    welcome: bool,
    whats_new: bool,
    crash: bool,
    /// Diagnostics opened from the sign-in screen, which has no Settings.
    help: Option<super::page::HelpState>,
}

impl Notices {
    fn load(&mut self, signed_in: bool) {
        if self.loaded || super::dir().is_none() {
            return;
        }
        self.loaded = true;
        self.crash = crash::take_pending();
        let welcomed = read(WELCOMED).is_some();
        // Someone signed in already has used zalor before.
        self.welcome = !welcomed && !signed_in;
        let seen = read(SEEN_VERSION);
        self.whats_new = !self.welcome && seen.as_deref() != Some(VERSION);
        if !welcomed && signed_in {
            save(WELCOMED, "1");
        }
    }

    /// Whether the welcome stands in place of the sign-in screen. `set_language` is the
    /// language picked on it, stored by the caller.
    pub(crate) fn welcome(&mut self, ui: &mut Ui, set_language: &mut Option<Lang>) -> bool {
        self.load(false);
        if !self.welcome {
            return false;
        }
        if welcome_screen(ui, set_language) {
            save(WELCOMED, "1");
            save(SEEN_VERSION, VERSION);
            self.welcome = false;
        }
        true
    }

    /// The crash offer and the "What's new" line over the signed-in window. Returns the
    /// Help view the user asked for.
    pub(crate) fn over_main(&mut self, ctx: &egui::Context) -> Option<super::page::View> {
        self.load(true);
        let mut open = None;
        if self.crash {
            if self.offer_crash(ctx) {
                open = Some(super::page::View::Diagnostics);
            }
        } else if self.whats_new {
            // Once: whether or not it is read, this version is not announced again.
            static MARKED: OnceLock<()> = OnceLock::new();
            MARKED.get_or_init(|| save(SEEN_VERSION, VERSION));
            egui::Area::new(egui::Id::unique("zalor-whats-new"))
                .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -space::XL])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(280.0_f32.min(ctx.content_rect().width() - 32.0));
                        let words = t("whatsnew.text");
                        match offer(ui, words, t("whatsnew.show"), t("common.dismiss")) {
                            Some(true) => {
                                open = Some(super::page::View::WhatsNew);
                                self.whats_new = false;
                            }
                            Some(false) => self.whats_new = false,
                            None => {}
                        }
                    });
                });
        }
        open
    }

    /// The crash offer. Returns whether "Show" was pressed.
    fn offer_crash(&mut self, ctx: &egui::Context) -> bool {
        let (choice, closed) = crate::modal::show(
            ctx,
            "zalor-crash-offer",
            t("crash.title"),
            400.0,
            true,
            |ui| offer(ui, t("crash.text"), t("crash.show"), t("crash.dismiss")),
        );
        self.crash = choice.is_none() && !closed;
        choice == Some(true)
    }

    /// Under the sign-in screen: a way to the diagnostics, and the crash offer. Signing in
    /// is what is most likely to go wrong the first time.
    pub(crate) fn signed_out(&mut self, ui: &mut Ui, state: &State) {
        if super::dir().is_none() {
            return;
        }
        let mut show = self.crash && self.offer_crash(ui.ctx());
        egui::Panel::bottom("zalor-signed-out-help")
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    show |= Button::text(t("help.diagnostics")).show(ui).clicked();
                });
            });
        if show {
            super::page::open(ui.ctx(), super::page::View::Diagnostics);
            self.help = Some(super::page::HelpState::default());
        }
        if let Some(page) = &mut self.help {
            let ((), closed) = crate::modal::show(
                ui.ctx(),
                "zalor-signed-out-diagnostics",
                t("help.diagnostics"),
                560.0,
                true,
                |ui| {
                    let room = (ui.ctx().content_rect().height() - 120.0).max(200.0);
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(pad::L))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(room)
                                .show(ui, |ui| super::page::show(ui, state, page));
                        });
                },
            );
            if closed {
                self.help = None;
            }
        }
    }
}

fn offer(ui: &mut Ui, words: &str, yes: &str, no: &str) -> Option<bool> {
    egui::Frame::new()
        .inner_margin(egui::Margin::same(pad::L))
        .show(ui, |ui| {
            ui.label(words);
            ui.add_space(space::M);
            ui.horizontal_wrapped(|ui| {
                let show = Button::primary(yes).show(ui).clicked();
                let dismiss = Button::secondary(no).show(ui).clicked();
                show.then_some(true).or(dismiss.then_some(false))
            })
            .inner
        })
        .inner
}

/// The widest the welcome's text runs.
const WIDTH: f32 = 440.0;

/// Returns whether "Continue" was pressed.
fn welcome_screen(ui: &mut Ui, set_language: &mut Option<Lang>) -> bool {
    let p = theme::palette(ui);
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let side = ((ui.available_width() - WIDTH) / 2.0).max(space::XL);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(side as i8, pad::XL))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::M;
                    ui.horizontal_wrapped(|ui| {
                        for lang in Lang::ALL {
                            let name = lang.native_name();
                            let button = if crate::i18n::language() == lang {
                                Button::secondary(name)
                            } else {
                                Button::text(name)
                            };
                            if button.show(ui).clicked() {
                                *set_language = Some(lang);
                            }
                        }
                    });
                    ui.label(
                        RichText::new(t("welcome_start.title"))
                            .font(theme::semibold(text::HEADLINE))
                            .color(p.text),
                    );
                    for key in [
                        "welcome_start.what",
                        "welcome_start.session",
                        "welcome_start.risk",
                        "welcome_start.permissions",
                    ] {
                        ui.label(RichText::new(t(key)).color(p.text));
                    }
                    Button::primary(t("welcome_start.continue"))
                        .show(ui)
                        .clicked()
                })
                .inner
        })
        .inner
}
