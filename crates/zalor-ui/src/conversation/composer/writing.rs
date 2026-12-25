//! The composer's side of [`crate::writing`]: quick-message filling, spelling and lists over an
//! input, the emoji offers, the windows it opens and the planned line.

use egui::text::CCursorRange;
use egui::text_edit::{TextEditOutput, TextEditState};
use egui::{Context, Id, Pos2, Ui};
use zalor_model::writing::{MAX_PLANNED, MAX_TEXT, PlanState, WritingOp};
use zalor_model::{ConvId, State, Timestamp};

use super::ComposerOutput;
use super::draft::Draft;
use super::editor::{Asked, Editor};
use super::suggest;
use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::i18n::{t, tf};
use crate::writing::panel::{self, Done, Library, Schedule};
use crate::writing::{checks, emoji_hint, spell, typing};

/// A writing tool picked from a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Later,
    Planned,
    Library,
    Editor,
    Spelling,
}

#[derive(Default)]
pub(super) struct Tools {
    schedule: Option<(ConvId, Schedule)>,
    planned: bool,
    spelling: bool,
    library: Option<Library>,
    editor: Option<(ConvId, Editor)>,
    ask_all: Option<(ConvId, u32)>,
    /// The person said yes, or pressed Send in the editor: send on the next pass.
    send: Option<(ConvId, bool)>,
    /// The word the emoji offers were closed for.
    dismissed: String,
    /// The word offered for now.
    offered: Option<String>,
}

/// Puts quick message `text` over `range`, its placeholders filled. `{clipboard}` asks the
/// system to paste where it stood. Returns the caret.
pub(super) fn insert_quick(
    ctx: &Context,
    state: &State,
    conv: &ConvId,
    draft: &mut Draft,
    range: std::ops::Range<usize>,
    text: &str,
) -> usize {
    let filled = suggest::fill_placeholders(state, conv, text, crate::time_fmt::now().0);
    let start = range.start;
    let end = draft.replace(range, &filled.text);
    match filled.clipboard {
        Some(at) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            start + at
        }
        None => end,
    }
}

/// Underlines and the word menu over an input, unless switched off here.
pub(super) fn spelling(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    output: &TextEditOutput,
    draft: &mut Draft,
    id: Id,
    ops: &mut Vec<WritingOp>,
) {
    let writing = state.writing();
    if !crate::chat_prefs::get(ui.ctx()).spellcheck || writing.spell_off.contains(conv) {
        return;
    }
    let composing = TextEditState::load(ui.ctx(), id).is_some_and(|s| s.preedit().is_some());
    let skip: Vec<_> = draft.mentions().iter().map(|m| m.range.clone()).collect();
    let choice = spell::decorate(ui, output, &draft.text, &writing.words, &skip, composing);
    match choice {
        Some(spell::Choice::Replace(range, word)) => {
            let caret = draft.replace(range, &word);
            let mut s = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            s.cursor
                .set_char_range(Some(CCursorRange::one(egui::text::CCursor::new(caret))));
            s.store(ui.ctx(), id);
            ui.ctx().memory_mut(|m| m.request_focus(id));
        }
        Some(spell::Choice::Add(word)) => ops.push(WritingOp::AddWord(word)),
        Some(spell::Choice::TurnOff) => ops.push(WritingOp::SpellOff(conv.clone(), true)),
        None => {}
    }
}

/// After the input changed: a list goes on. Returns the new caret.
pub(super) fn continue_list(ctx: &Context, id: Id, old: &str, draft: &mut Draft) -> Option<usize> {
    if draft.text == old {
        return None;
    }
    let state = TextEditState::load(ctx, id)?;
    if state.preedit().is_some() {
        return None;
    }
    let caret = state.cursor.char_range()?.primary.index.0;
    let (range, text) = typing::continue_list(old, &draft.text, caret)?;
    Some(draft.replace(range, &text))
}

impl Tools {
    /// Whether the offers are up, so that Escape is theirs.
    pub(super) fn offering(&self) -> bool {
        self.offered.is_some()
    }

    pub(super) fn dismiss_offers(&mut self) {
        if let Some(word) = self.offered.take() {
            self.dismissed = word;
        }
    }

    /// The emoji for the word at `caret`, in a strip ending at `corner`, the top right of the
    /// composer, so that it covers none of its buttons. Returns the one clicked.
    pub(super) fn offers(
        &mut self,
        ui: &Ui,
        text: &str,
        caret: Option<usize>,
        recent: &[String],
        corner: Pos2,
    ) -> Option<&'static str> {
        self.offered = None;
        let caret = caret.filter(|_| crate::chat_prefs::get(ui.ctx()).emoji_suggest)?;
        let phrases = emoji_hint::typed_phrases(text, caret);
        let (word, list) = emoji_hint::offers(&phrases, recent)?;
        if word == self.dismissed {
            return None;
        }
        self.offered = Some(word);
        let mut picked = None;
        let mut close = false;
        egui::Area::new(Id::unique("zalor-emoji-offers"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(corner)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let side = crate::input_mode::target(ui.ctx(), 28.0);
                        for emoji in list {
                            if crate::emoji_art::button(ui, emoji, 20.0, side).clicked() {
                                picked = Some(emoji);
                            }
                        }
                        close = IconButton::new(crate::icons::X, t("common.close"))
                            .size(24.0)
                            .show(ui)
                            .clicked();
                    });
                });
            });
        if close {
            self.dismiss_offers();
        }
        picked
    }

    pub(super) fn run(&mut self, tool: Tool, state: &State, conv: &ConvId, draft: &Draft) {
        match tool {
            // Only what the list will take: the input is emptied into it.
            Tool::Later
                if !draft.text.trim().is_empty()
                    && draft.text.chars().count() <= MAX_TEXT
                    && draft.attachments.is_empty()
                    && state.writing_loaded()
                    && state.writing().planned.len() < MAX_PLANNED
                    && state.conversation(conv).is_some() =>
            {
                self.schedule = Some((conv.clone(), Schedule::new(None)));
            }
            // Nothing to plan: show what is planned.
            Tool::Later | Tool::Planned => self.planned = true,
            Tool::Library => {
                if state.writing_loaded() {
                    self.library = Some(Library::default());
                }
            }
            Tool::Spelling => self.spelling = state.writing_loaded(),
            Tool::Editor => self.editor = Some((conv.clone(), Editor::default())),
        }
    }

    /// The line about planned messages above the input.
    pub(super) fn line(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) {
        let (mut here, mut stuck) = (0, 0);
        for p in panel::listed(state) {
            here += usize::from(p.conv == *conv);
            stuck += usize::from(!matches!(p.state, PlanState::Waiting | PlanState::Going));
        }
        let label = if stuck > 0 {
            tf("writing.planned_stuck", &[("n", &stuck.to_string())])
        } else if here > 0 {
            tf("writing.planned_here", &[("n", &here.to_string())])
        } else {
            return;
        };
        crate::widgets::chip_inset().show(ui, |ui| {
            if Button::text(&label).show(ui).clicked() {
                self.planned = true;
            }
        });
    }

    /// Whether this send of `draft` waits for an answer first.
    pub(super) fn holds_send(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
        draft: &Draft,
    ) -> bool {
        if self
            .send
            .take()
            .is_some_and(|(c, asked)| c == *conv && asked)
        {
            return false;
        }
        let n = checks::mention_all(ctx, state, conv, &draft.to_rich());
        self.ask_all = n.map(|n| (conv.clone(), n));
        n.is_some()
    }

    /// Whether a window asked for the draft of `conv` to be sent.
    pub(super) fn wants_send(&self, conv: &ConvId) -> bool {
        self.send.as_ref().is_some_and(|(c, _)| c == conv)
    }

    /// The open windows.
    pub(super) fn windows(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
        draft: &mut Draft,
        now: Timestamp,
        out: &mut Vec<ComposerOutput>,
    ) {
        let mut ops = Vec::new();
        let mut done = Vec::new();
        // A window belongs to the chat it was opened in.
        self.schedule
            .take_if(|(c, s)| c != conv && s.replan.is_none());
        self.editor.take_if(|(c, _)| c != conv);
        self.ask_all.take_if(|(c, _)| c != conv);
        if let Some((_, editor)) = &mut self.editor {
            match editor.show(ctx, state, conv, draft, &mut ops) {
                Asked::Stay => {}
                Asked::Close => self.editor = None,
                Asked::Send => {
                    self.editor = None;
                    self.send = Some((conv.clone(), false));
                    ctx.request_repaint();
                }
                Asked::Later => {
                    self.editor = None;
                    self.run(Tool::Later, state, conv, draft);
                }
            }
        }
        if let Some((_, schedule)) = &mut self.schedule {
            let marked = state.armed_urgency(conv).is_some();
            let before = done.len();
            if !schedule.show(ctx, conv, draft, now, marked, &mut done) {
                // The mark does not stay on for the next message typed.
                if marked && schedule.replan.is_none() && done.len() > before {
                    out.push(ComposerOutput::Urgency(None));
                }
                self.schedule = None;
            }
        }
        if self.planned {
            let (open, reschedule) = panel::planned(ctx, state, &mut done);
            self.planned = open;
            if let Some(id) = reschedule {
                self.schedule = Some((conv.clone(), Schedule::new(Some(id))));
            }
        }
        if self.spelling {
            self.spelling = panel::spelling(ctx, state, conv, &mut done);
        }
        if let Some(library) = &mut self.library
            && !library.show(ctx, state, &draft.text, &mut done)
        {
            self.library = None;
        }
        if let Some((_, members)) = self.ask_all
            && let Some(yes) = panel::ask_mention_all(ctx, members)
        {
            self.ask_all = None;
            if yes {
                self.send = Some((conv.clone(), true));
                ctx.request_repaint();
            }
        }
        for item in done {
            match item {
                Done::Op(op) => ops.push(op),
                Done::Insert(text) => {
                    let end = draft.text.chars().count();
                    let caret = insert_quick(ctx, state, conv, draft, end..end, &text);
                    let id = super::input_id();
                    let mut s = TextEditState::load(ctx, id).unwrap_or_default();
                    s.cursor
                        .set_char_range(Some(CCursorRange::one(egui::text::CCursor::new(caret))));
                    s.store(ctx, id);
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
        }
        out.extend(ops.into_iter().map(ComposerOutput::Writing));
    }
}
