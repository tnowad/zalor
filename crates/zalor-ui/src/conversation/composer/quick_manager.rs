//! The quick-message manager, after the official `QM_MANAGER`, `QM_MODIFIER` and `QM_DELETION`
//! dialogs (compact-app-pc.js @17362275, @18387312, @19014265): the list with its count
//! ("Quick messages (n/50)"), Create, an editor with the keyword field (letters and digits only,
//! 20 characters, "n/20") and the content field (2800 characters, "N characters left" from the
//! last 10), and a delete confirmation. Pictures cannot be added here: an item that has one keeps
//! it when its text is edited.
//!
//! The saves and deletes go to the model ([`zalor_model::State::save_quick_message`]); the dialog
//! closes when the answer comes ([`zalor_model::State::quick_outcome`]), and the refreshed list
//! feeds the `/` suggestions.

use crate::tokens::{pad, space};
use egui::{RichText, Ui};
use zalor_model::quick::{self, MAX_CONTENT, MAX_ITEMS, MAX_KEYWORD, WARN_REMAINING};
use zalor_model::{QuickError, QuickMessage, QuickOp, State};

use super::{ComposerOutput, Request};
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::loading;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::tokens::size;
use crate::{icons, input_mode, modal, theme};

/// What the dialog asks the model for.
#[derive(Clone, PartialEq, Eq)]
pub enum QuickAction {
    Save {
        id: Option<u64>,
        keyword: String,
        text: String,
    },
    Delete(u64),
}

zalo_redact::redacted_debug!(
    enum QuickAction {
        Save,
        Delete,
    }
);

/// The editor of one quick message.
struct Form {
    id: Option<u64>,
    keyword: String,
    content: String,
    /// The item has a picture, so its text may be empty.
    media: bool,
    /// The keyword field dropped something the user typed: show the tip.
    tip: bool,
    error: Option<String>,
    focus: bool,
}

/// The manager's state.
#[derive(Default)]
pub(crate) struct Manager {
    open: bool,
    form: Option<Form>,
    /// The item awaiting the delete confirmation.
    confirm: Option<u64>,
    /// A line under the title: the last success or failure.
    flash: Option<(String, bool)>,
    /// The newest outcome this dialog has handled.
    seen: u64,
    /// Waiting for the answer to a save or delete.
    waiting: bool,
}

/// Whether the editor may save: a shortcut, and text unless the item has a picture.
/// A keyword's column in the list, at most.
const KEYWORD_WIDTH: f32 = 96.0;

pub(crate) fn can_save(keyword: &str, content: &str, media: bool) -> bool {
    !keyword.is_empty() && (media || !content.trim().is_empty())
}

/// The first line of a message, for the list.
fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

impl Manager {
    /// Opens the dialog (the list is requested by the caller's output).
    pub(crate) fn open(&mut self, state: &State) {
        *self = Self {
            open: true,
            seen: state.quick_outcome().map_or(0, |(s, _)| s),
            ..Self::default()
        };
    }

    /// The editor of a new message, without the click on "Create".
    #[cfg(test)]
    pub(super) fn create_for_test(&mut self, state: &State) {
        self.open(state);
        self.form = Some(Form {
            id: None,
            keyword: "chao".into(),
            content: "Chào {name}, mình là {me}".into(),
            media: false,
            tip: false,
            error: None,
            focus: false,
        });
    }

    #[allow(clippy::too_many_lines)] // the list, with its buttons, in one pass
    pub(crate) fn show(&mut self, ui: &mut Ui, state: &State, out: &mut Vec<ComposerOutput>) {
        if !self.open {
            return;
        }
        self.take_outcome(state);
        let ctx = ui.ctx().clone();
        let list: Vec<QuickMessage> = state
            .composer()
            .quick_messages()
            .map(<[QuickMessage]>::to_vec)
            .unwrap_or_default();
        let loaded = state.composer().quick_messages().is_some();
        let title = tf(
            "qm.title",
            &[
                ("n", &list.len().to_string()),
                ("max", &MAX_ITEMS.to_string()),
            ],
        );
        let busy = state.quick_busy();
        let mut start: Option<Option<QuickMessage>> = None;
        let mut delete = None;
        let ((), closed) = modal::show(&ctx, "zalor-quick-manager", &title, 440.0, true, |ui| {
            let p = theme::palette(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::same(pad::XL))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some((text, ok)) = &self.flash {
                            let color = if *ok { p.primary } else { p.error };
                            ui.label(RichText::new(text).small().color(color));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if Button::primary(t("qm.create"))
                                .enabled(loaded && !busy)
                                .show(ui)
                                .clicked()
                            {
                                if list.len() >= MAX_ITEMS {
                                    self.flash = Some((
                                        tf("qm.limit", &[("max", &MAX_ITEMS.to_string())]),
                                        false,
                                    ));
                                } else {
                                    start = Some(None);
                                }
                            }
                        });
                    });
                    ui.add_space(space::M);
                    if !loaded {
                        loading::show(ui, None);
                    } else if list.is_empty() {
                        EmptyState::new(t("qm.empty_title"))
                            .detail(t("qm.empty_hint"))
                            .show(ui);
                    }
                    for m in &list {
                        ui.horizontal(|ui| {
                            ui.set_min_height(input_mode::target(ui.ctx(), size::CONTROL));
                            ui.add_sized(
                                [KEYWORD_WIDTH.min(ui.available_width() * 0.3), 20.0],
                                egui::Label::new(RichText::new(format!("/{}", m.keyword)).strong())
                                    .truncate(),
                            );
                            let text = if m.text.is_empty() && m.media {
                                t("qm.has_photo")
                            } else {
                                first_line(&m.text)
                            };
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if IconButton::new(
                                        crate::log_extras::icons::TRASH,
                                        t("common.delete"),
                                    )
                                    .enabled(!busy)
                                    .color(Some(p.error))
                                    .show(ui)
                                    .clicked()
                                    {
                                        delete = Some(m.id);
                                    }
                                    if IconButton::new(icons::PENCIL_SIMPLE, t("qm.edit"))
                                        .enabled(!busy)
                                        .show(ui)
                                        .clicked()
                                    {
                                        start = Some(Some(m.clone()));
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text).color(p.text_secondary),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&m.text);
                                },
                            );
                        });
                        ui.separator();
                    }
                });
        });
        if closed && self.form.is_none() && self.confirm.is_none() {
            self.open = false;
        }
        if let Some(item) = start {
            self.flash = None;
            self.form = Some(match item {
                Some(m) => Form {
                    id: Some(m.id),
                    keyword: m.keyword,
                    content: m.text,
                    media: m.media,
                    tip: false,
                    error: None,
                    focus: true,
                },
                None => Form {
                    id: None,
                    keyword: String::new(),
                    content: String::new(),
                    media: false,
                    tip: false,
                    error: None,
                    focus: true,
                },
            });
        }
        if let Some(id) = delete {
            self.flash = None;
            self.confirm = Some(id);
        }
        self.form_dialog(&ctx, state, out);
        self.confirm_dialog(&ctx, out);
    }

    /// Handles a new save or delete outcome.
    fn take_outcome(&mut self, state: &State) {
        let Some((seq, outcome)) = state.quick_outcome() else {
            return;
        };
        if seq <= self.seen {
            return;
        }
        self.seen = seq;
        self.waiting = false;
        match &outcome.error {
            None => {
                self.form = None;
                self.confirm = None;
                let key = match outcome.op {
                    QuickOp::Create => "qm.created",
                    QuickOp::Update => "qm.updated",
                    QuickOp::Delete => "qm.deleted",
                };
                self.flash = Some((t(key).to_owned(), true));
            }
            Some(error) => {
                let text = match error {
                    QuickError::Duplicate => t("qm.dup").to_owned(),
                    QuickError::LimitReached => tf("qm.limit", &[("max", &MAX_ITEMS.to_string())]),
                    QuickError::Failed(m) if !m.is_empty() => m.clone(),
                    QuickError::Empty | QuickError::Failed(_) => t("qm.error").to_owned(),
                };
                if let Some(form) = &mut self.form {
                    form.error = Some(text);
                } else {
                    self.confirm = None;
                    self.flash = Some((text, false));
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)] // the two fields, counters and button in one pass
    fn form_dialog(&mut self, ctx: &egui::Context, state: &State, out: &mut Vec<ComposerOutput>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let busy = state.quick_busy() || self.waiting;
        let title = if form.id.is_some() {
            t("qm.form_edit")
        } else {
            t("qm.form_create")
        };
        let form_body = |ui: &mut egui::Ui, form: &mut Form| {
            let p = theme::palette(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::same(pad::XL))
                .show(ui, |ui| {
                    let mut raw = form.keyword.clone();
                    let response = TextField::new("zalor-quick-keyword", &mut raw)
                        .hint(t("qm.keyword_hint"))
                        .enabled(!busy)
                        .show(ui);
                    if form.focus {
                        response.request_focus();
                        form.focus = false;
                    }
                    ui.label(
                        RichText::new(format!("{}/{MAX_KEYWORD}", form.keyword.chars().count()))
                            .small()
                            .color(p.text_secondary),
                    );
                    if raw != form.keyword {
                        let cleaned = quick::clean_keyword(&raw);
                        form.tip = cleaned != raw.trim();
                        form.keyword = cleaned;
                        form.error = None;
                    }
                    if form.tip {
                        ui.label(
                            RichText::new(t("qm.keyword_tip"))
                                .small()
                                .color(p.text_secondary),
                        );
                    }
                    ui.add_space(space::M);
                    let before = form.content.clone();
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::multiline(&mut form.content)
                            .hint_text(t("qm.content_hint"))
                            // A short window keeps the line under the box in view.
                            .desired_rows(if ui.ctx().content_rect().height() < 480.0 {
                                3
                            } else {
                                7
                            })
                            .desired_width(f32::INFINITY),
                    );
                    if form.content != before {
                        form.error = None;
                        if quick::remaining(&form.content) < 0 {
                            form.content = form.content.chars().take(MAX_CONTENT).collect();
                        }
                    }
                    ui.label(
                        RichText::new(t("qm.placeholders"))
                            .small()
                            .color(p.text_secondary),
                    );
                    let left = quick::remaining(&form.content);
                    if left <= isize::try_from(WARN_REMAINING).unwrap_or(10) {
                        crate::components::note::error(
                            ui,
                            tf("qm.chars_left", &[("n", &left.to_string())]),
                        );
                    }
                    if form.media {
                        ui.label(RichText::new(t("qm.has_photo")).color(p.text_secondary));
                    }
                    if let Some(error) = &form.error {
                        ui.add_space(space::XS);
                        crate::components::note::error(ui, error);
                    }
                });
        };
        let (save, closed) = modal::show_form(
            ctx,
            "zalor-quick-form",
            title,
            380.0,
            !busy,
            &mut *form,
            form_body,
            |ui, form| {
                let label = if form.id.is_some() {
                    t("common.save")
                } else {
                    t("qm.create")
                };
                let ok = can_save(&form.keyword, &form.content, form.media) && !busy;
                Footer::new(label)
                    .without_cancel()
                    .enabled(ok)
                    .show(ui)
                    .is_some()
            },
        );
        if save {
            self.waiting = true;
            out.push(ComposerOutput::Quick(QuickAction::Save {
                id: form.id,
                keyword: form.keyword.clone(),
                text: form.content.clone(),
            }));
        } else if closed {
            self.form = None;
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context, out: &mut Vec<ComposerOutput>) {
        let Some(id) = self.confirm else {
            return;
        };
        let (choice, ()) = ConfirmDialog::new(
            "zalor-quick-delete",
            t("qm.delete_title"),
            t("common.delete"),
        )
        .width(380.0)
        .danger()
        .show(ctx, |ui| {
            ui.label(t("qm.delete_body"));
        });
        let yes = choice == Some(Choice::Confirm);
        let closed = choice == Some(Choice::Cancel);
        if yes {
            self.waiting = true;
            out.push(ComposerOutput::Quick(QuickAction::Delete(id)));
        } else if closed {
            self.confirm = None;
        }
    }
}

/// Asks the model for the list when the dialog opens.
pub(super) fn request(out: &mut Vec<ComposerOutput>) {
    out.push(ComposerOutput::Request(Request::QuickMessages));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_needs_a_shortcut_and_text_unless_there_is_a_picture() {
        assert!(!can_save("", "hello", false));
        assert!(!can_save("hi", "   ", false));
        assert!(can_save("hi", "hello", false));
        assert!(can_save("hi", "", true));
        assert_eq!(first_line("a\nb"), "a");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn the_form_keeps_its_button_in_view() {
        let state = crate::responsive_tests::signed_in_state();
        let mut manager = Manager {
            open: true,
            form: Some(Form {
                id: None,
                keyword: "hi".into(),
                content: "A greeting that goes on. ".repeat(40),
                media: false,
                tip: true,
                error: None,
                focus: false,
            }),
            ..Manager::default()
        };
        crate::responsive_tests::fits_a_finger("quick message form", |ui| {
            manager.show(ui, &state, &mut Vec::new());
        });
    }

    /// A phone lying down, in the longer language: the line that explains the placeholders is
    /// all in view without scrolling.
    #[test]
    fn a_short_window_shows_the_placeholder_line_whole() {
        let state = crate::responsive_tests::signed_in_state();
        crate::i18n::with_lang(crate::i18n::Lang::Vi, || {
            let mut manager = Manager::default();
            manager.create_for_test(&state);
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 360.0));
            let mut seen = None;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..egui::RawInput::default()
                };
                let mut out = ctx.run_ui(input, |ui| manager.show(ui, &state, &mut Vec::new()));
                out.textures_delta.clear();
                seen = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.text() == crate::i18n::t("qm.placeholders") =>
                    {
                        Some((t.galley.rect.translate(t.pos.to_vec2()), s.clip_rect))
                    }
                    _ => None,
                });
            }
            let (line, clip) = seen.expect("the line is drawn");
            assert!(clip.contains_rect(line), "{line:?} in {clip:?}");
        });
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn deleting_a_quick_message_fits() {
        let mut manager = Manager {
            confirm: Some(1),
            ..Manager::default()
        };
        fits_a_finger("zalor-quick-delete", |ui| {
            manager.confirm_dialog(ui.ctx(), &mut Vec::new());
        });
    }
}
