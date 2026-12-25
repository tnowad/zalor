//! The first start's welcome, the crash offer and the quiet "What's new" line.
//!
//! All of them keep their marks in the diagnostics folder, so none shows without it.

use std::path::PathBuf;

use egui::{RichText, Ui};
use zalor_model::State;

use super::{crash, read_in, save_in};
use crate::components::button::Button;
use crate::i18n::{Lang, t};
use crate::layout::{self, LayoutMode};
use crate::theme;
use crate::tokens::{pad, space, text};

pub(crate) const WELCOMED: &str = "welcome-seen";
pub(crate) const SEEN_VERSION: &str = "seen-version";

/// The release this build belongs to, without what marks one nightly from another.
pub(crate) fn release() -> &'static str {
    let version = env!("CARGO_PKG_VERSION");
    version.split(['-', '+']).next().unwrap_or(version)
}

/// Raised with every change of the notes, so that they are announced once more, also to someone
/// who updates from one nightly of a release to the next.
const EDITION: u32 = 3;

/// What is noted as seen: the release and the edition of its notes.
pub(crate) fn mark() -> String {
    format!("{}+{EDITION}", release())
}

/// What is new in the release `whatsnew.version` names, in short words for a user.
const NOTES: [&str; 7] = [
    "whatsnew.note.paste",
    "whatsnew.note.calls",
    "whatsnew.note.block",
    "whatsnew.note.web",
    "whatsnew.note.catchup",
    "whatsnew.note.offline",
    "whatsnew.note.history",
];

/// The notes about `release`; none when nobody wrote them, and then nothing is said.
pub(crate) fn notes_for(release: &str) -> Vec<&'static str> {
    if t("whatsnew.version") == release {
        NOTES.map(t).to_vec()
    } else {
        Vec::new()
    }
}

/// What the window keeps between frames.
#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent notices")]
pub(crate) struct Notices {
    /// Where the marks are.
    dir: Option<PathBuf>,
    loaded: bool,
    /// The hints were readied for this run.
    hinted: bool,
    welcome: bool,
    whats_new: bool,
    /// The notes are noted as announced.
    marked: bool,
    crash: bool,
    /// Diagnostics opened from the sign-in screen, which has no Settings.
    help: Option<super::page::HelpState>,
}

impl Notices {
    pub(crate) fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            ..Self::default()
        }
    }

    fn load(&mut self, signed_in: bool) {
        let Some(dir) = self.dir.as_deref().filter(|_| !self.loaded) else {
            return;
        };
        self.loaded = true;
        self.crash = crash::take_pending(dir);
        let welcomed = read_in(dir, WELCOMED).is_some();
        // Someone signed in already has used zalor before.
        self.welcome = !welcomed && !signed_in;
        let seen = read_in(dir, SEEN_VERSION);
        self.whats_new = !self.welcome && seen.as_deref() != Some(mark().as_str());
        if !welcomed && signed_in {
            save_in(dir, WELCOMED, "1");
        }
    }

    fn save(&self, name: &str, text: &str) {
        if let Some(dir) = &self.dir {
            save_in(dir, name, text);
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
            self.save(WELCOMED, "1");
            self.save(SEEN_VERSION, &mark());
            self.welcome = false;
        }
        true
    }

    /// The crash offer and the "What's new" line over the signed-in window. Returns the
    /// Help view the user asked for.
    pub(crate) fn over_main(
        &mut self,
        ctx: &egui::Context,
        busy: bool,
    ) -> Option<super::page::View> {
        self.load(true);
        if let Some(dir) = self.dir.as_deref().filter(|_| !self.hinted) {
            super::hints::arm(ctx, dir);
            self.hinted = true;
        }
        // Signed in from under the sign-in screen's diagnostics: it is not there next time.
        self.help = None;
        let mut open = None;
        if self.crash {
            if self.offer_crash(ctx) {
                open = Some(super::page::View::Diagnostics);
            }
        } else if self.whats_new && !busy && !notes_for(release()).is_empty() {
            // Once: whether or not they are read, these notes are not announced again.
            if !self.marked {
                self.marked = true;
                self.save(SEEN_VERSION, &mark());
            }
            // Clear of the tab bar under a narrow window's lists; over the chat list in a
            // wide one.
            let width = ctx.content_rect().width();
            let (side, at) = if LayoutMode::for_width(width).single_pane() {
                let up = layout::NAV_BAR_HEIGHT + space::S;
                (egui::Align2::CENTER_BOTTOM, [0.0, -up])
            } else {
                let right = crate::rail::WIDTH + space::M;
                (egui::Align2::LEFT_BOTTOM, [right, -space::M])
            };
            egui::Area::new(egui::Id::unique("zalor-whats-new"))
                .anchor(side, at)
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
    pub(crate) fn signed_out(&mut self, ui: &mut Ui, state: &State, fill: egui::Color32) {
        if self.dir.is_none() {
            return;
        }
        let mut show = self.crash && self.offer_crash(ui.ctx());
        egui::Panel::bottom("zalor-signed-out-help")
            .frame(egui::Frame::new().fill(fill))
            .show_separator_line(false)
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

/// What the welcome says. Its warning is three statements that must all stay: zalor is not
/// Zalo's (`what`), Zalo can lock the account, also for good (`risk`), and only an account that
/// can be lost should be used (`lose`).
const LINES: [&str; 5] = [
    "welcome_start.what",
    "welcome_start.session",
    "welcome_start.risk",
    "welcome_start.lose",
    "welcome_start.permissions",
];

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
                    for key in LINES {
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

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_crash_offer_fits() {
        let mut notices = Notices::default();
        fits_a_finger("zalor-crash-offer", |ui| {
            notices.offer_crash(ui.ctx());
        });
    }
}

#[cfg(test)]
mod signed_out_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_diagnostics_before_sign_in_fit() {
        let mut notices = Notices {
            dir: Some(std::env::temp_dir().join("zalor-no-such-folder")),
            help: Some(super::super::page::HelpState::default()),
            ..Notices::default()
        };
        let state = State::new();
        fits_a_finger("zalor-signed-out-diagnostics", |ui| {
            notices.signed_out(ui, &state, egui::Color32::BLACK);
        });
    }
}

#[cfg(test)]
mod warning_tests {
    use super::*;
    use crate::i18n::with_lang;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_warning_keeps_its_three_statements() {
        for key in [
            "welcome_start.what",
            "welcome_start.risk",
            "welcome_start.lose",
        ] {
            assert!(LINES.contains(&key), "{key} is not shown");
            for lang in Lang::ALL {
                with_lang(lang, || assert_ne!(t(key), key, "{key} has no words"));
            }
        }
    }

    #[test]
    fn the_welcome_fits() {
        fits_a_finger("zalor-welcome", |ui| {
            welcome_screen(ui, &mut None);
        });
    }
}
