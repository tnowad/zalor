//! The large editor for long messages: the composer's own draft, with its formatting, a
//! preview, undo and the earlier versions. Closing it keeps the text in the input.

use chrono::{Local, TimeZone};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Context, Id, Key, Modifiers, TextBuffer, TextEdit, Ui};
use zalor_model::writing::{DraftVersion, WritingOp};
use zalor_model::{ConvId, State};

use super::draft::{Draft, SyncOutcome};
use super::{FONT, format, styled, take_key};
use crate::components::button::Button;
use crate::components::dialog::Footer;
use crate::i18n::t;
use crate::modal;
use crate::tokens::{pad, space};
use crate::writing::typing;

const WIDTH: f32 = 720.0;
/// How often a version is kept while writing, in seconds.
const VERSION_EVERY: f64 = 60.0;

/// What the editor asks for besides changing the draft.
pub(super) enum Asked {
    Stay,
    Close,
    Send,
    Later,
}

#[derive(Default)]
pub(super) struct Editor {
    preview: bool,
    versions: bool,
    kept_at: f64,
    opened: bool,
}

fn input() -> Id {
    Id::unique("zalor-large-editor")
}

impl Editor {
    pub(super) fn show(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
        draft: &mut Draft,
        ops: &mut Vec<WritingOp>,
    ) -> Asked {
        let now = ctx.input(|i| i.time);
        if !self.opened || now - self.kept_at > VERSION_EVERY {
            self.opened = true;
            self.kept_at = now;
            keep(conv, draft, ops);
        }
        let mut this = (self, draft);
        let (footer, closed) = modal::show_form(
            ctx,
            "zalor-editor",
            t("writing.editor_title"),
            WIDTH,
            true,
            &mut this,
            |ui, (this, draft)| {
                crate::components::dialog::body(ui, |ui| this.body(ui, state, conv, draft, ops));
            },
            |ui, (_, draft)| {
                Footer::new(t("outbox.send"))
                    .enabled(!draft.text.trim().is_empty())
                    .cancel_label(t("common.close"))
                    .more(&[t("writing.send_later")])
                    .show_more(ui)
            },
        );
        let asked = match footer {
            (_, Some(_)) => Asked::Later,
            (Some(crate::components::dialog::Choice::Confirm), _) => Asked::Send,
            (Some(crate::components::dialog::Choice::Cancel), _) => Asked::Close,
            _ if closed => Asked::Close,
            _ => Asked::Stay,
        };
        if !matches!(asked, Asked::Stay) {
            keep(conv, this.1, ops);
        }
        asked
    }

    #[allow(clippy::too_many_lines)] // one pass: bar, preview or input
    fn body(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        draft: &mut Draft,
        ops: &mut Vec<WritingOp>,
    ) {
        let ctx = ui.ctx().clone();
        let id = input();
        let composing = TextEditState::load(&ctx, id).is_some_and(|s| s.preedit().is_some());
        let n = draft.text.chars().count();
        let sel = TextEditState::load(&ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map_or(n..n, |r| {
                let [a, b] = r.sorted_cursors();
                a.index.0.min(n)..b.index.0.min(n)
            });
        let mut caret = None;
        ui.horizontal_wrapped(|ui| {
            let undo = ui.add_enabled_ui(draft.can_undo() && !composing, |ui| {
                Button::text(t("writing.undo")).show(ui)
            });
            if undo.inner.clicked() && draft.undo() {
                caret = Some(draft.text.chars().count());
            }
            let redo = ui.add_enabled_ui(draft.can_redo() && !composing, |ui| {
                Button::text(t("writing.redo")).show(ui)
            });
            if redo.inner.clicked() && draft.redo() {
                caret = Some(draft.text.chars().count());
            }
            let preview = if self.preview {
                t("writing.write")
            } else {
                t("writing.preview")
            };
            if Button::secondary(preview).show(ui).clicked() {
                self.preview = !self.preview;
            }
            if Button::text(t("writing.versions")).show(ui).clicked() {
                self.versions = !self.versions;
            }
        });
        if self.versions {
            self.versions_list(ui, state, conv, draft, ops);
        }
        let p = crate::theme::palette(ui);
        let height = (ui.ctx().content_rect().height() - 260.0).clamp(100.0, 380.0);
        if self.preview {
            egui::ScrollArea::vertical()
                .id_salt("zalor-editor-preview")
                .max_height(height)
                .show(ui, |ui| {
                    let job = styled::editor_job(
                        &draft.text,
                        draft.styles(),
                        draft.line_styles(),
                        draft.mentions(),
                        FONT,
                        p.text,
                        p.primary,
                        ui.available_width(),
                    );
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                    ui.painter().galley(rect.min, galley.clone(), p.text);
                    crate::emoji_art::paint(ui.painter(), &galley, rect.min, p.text);
                    styled::paint_markers(
                        ui.painter(),
                        &galley,
                        rect.min,
                        draft.line_styles(),
                        FONT,
                        p.text_secondary,
                    );
                });
            return;
        }
        if !composing {
            format::bar_wrapped(ui, draft, &sel);
        }
        if ui.memory(|m| m.has_focus(id)) && !composing {
            ui.input_mut(|i| {
                typing::clean_paste_events(i);
                if take_key(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || take_key(i, Modifiers::COMMAND, Key::Y)
                {
                    if draft.redo() {
                        caret = Some(draft.text.chars().count());
                    }
                } else if take_key(i, Modifiers::COMMAND, Key::Z) && draft.undo() {
                    caret = Some(draft.text.chars().count());
                }
            });
        }
        let old = draft.text.clone();
        let styles = draft.styles().to_vec();
        let lines = draft.line_styles().to_vec();
        let mentions = draft.mentions().to_vec();
        egui::ScrollArea::vertical()
            .id_salt("zalor-editor-scroll")
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, wrap: f32| {
                    let job = styled::editor_job(
                        buf.as_str(),
                        &styles,
                        &lines,
                        &mentions,
                        FONT,
                        p.text,
                        p.primary,
                        wrap,
                    );
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let output = TextEdit::multiline(&mut draft.text)
                    .id(id)
                    .hint_text(t("writing.editor_hint"))
                    .font(crate::theme::regular(FONT))
                    .margin(egui::Margin::symmetric(pad::M, pad::M))
                    .desired_width(f32::INFINITY)
                    .desired_rows(8)
                    .layouter(&mut layouter)
                    .show(ui);
                crate::emoji_art::paint(ui.painter(), &output.galley, output.galley_pos, p.text);
                styled::paint_markers(
                    ui.painter(),
                    &output.galley,
                    output.galley_pos,
                    &lines,
                    FONT,
                    p.text_secondary,
                );
                crate::keyboard::set(&output.response, crate::keyboard::Kind::Message);
                super::writing::spelling(ui, state, conv, &output, draft, id, ops);
            });
        if let SyncOutcome::Rewritten { cursor } = draft.sync(&old) {
            caret = Some(cursor);
        }
        if let Some(c) = super::writing::continue_list(&ctx, id, &old, draft) {
            caret = Some(c);
        }
        if let Some(caret) = caret {
            let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
            s.cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
            s.store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        ui.add_space(space::S);
        crate::components::note::muted(
            ui,
            crate::i18n::tf(
                "writing.characters",
                &[("n", &draft.text.chars().count().to_string())],
            ),
        );
    }

    fn versions_list(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        draft: &mut Draft,
        ops: &mut Vec<WritingOp>,
    ) {
        let versions: Vec<&DraftVersion> = state
            .writing()
            .versions
            .iter()
            .filter(|v| v.conv == *conv)
            .rev()
            .collect();
        if versions.is_empty() {
            crate::components::note::muted(ui, t("writing.no_versions"));
        }
        for v in versions {
            let at = Local
                .timestamp_millis_opt(v.at)
                .single()
                .map_or_else(String::new, |d| d.format("%H:%M %d/%m").to_string());
            let first: String = v
                .text
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(40)
                .collect();
            if Button::text(&format!("{at}  {first}")).show(ui).clicked() {
                keep(conv, draft, ops);
                let attachments = std::mem::take(&mut draft.attachments);
                let quote = draft.quote.take();
                draft.checkpoint();
                *draft = Draft::from_rich(&v.text, quote);
                draft.attachments = attachments;
                self.versions = false;
            }
        }
    }
}

fn keep(conv: &ConvId, draft: &Draft, ops: &mut Vec<WritingOp>) {
    if !draft.text.trim().is_empty() {
        ops.push(WritingOp::KeepVersion {
            conv: conv.clone(),
            text: draft.to_rich(),
        });
    }
}
