//! The message composer, modelled on the official one (docs/re/rich-text.md):
//! - a reply chip, pasted-image chips and the upload progress chips (`attach::chips`);
//! - the toolbar, in the official order: sticker, photo, file, name card, screenshot, format,
//!   quick message, bank account, then a More menu with poll, reminder and note;
//! - the format bar;
//! - the input, a WYSIWYG text edit ([`styled::editor_job`]) over a [`Draft`] that keeps
//!   styles, list lines and atomic `@mention` tokens;
//! - the emoji picker, and the send or quick-like button.
//!
//! Typing `@` in a group suggests members (and `@All` when allowed), and `/` suggests quick
//! messages. Enter sends, and Shift+Enter starts a new line. While an IME composition is open,
//! Enter is left to the text edit.
//!
//! The composer draws from `&State` and returns [`ComposerOutput`]s. [`apply`] turns them into
//! model intents. Toolbar features that belong to other parts of the app come out as
//! [`ComposerAction`]s ([`action`]).

pub mod action;
mod command;
mod draft;
mod format;
mod gifs;
pub mod icons;
mod link_preview;
mod panel;
mod persist;
pub(crate) mod quick_manager;
mod sheet_paste;
pub(crate) mod shortcuts;
mod sticker_suggest;
mod stickers;
pub(crate) use stickers::favorite_on_right_click;
pub mod styled;
mod suggest;
mod toolbar;
mod urgency;

use crate::i18n::{t, tf};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Id, Key, Modifiers, TextBuffer, TextEdit, Ui};
use zalor_model::group_admin::Action;
use zalor_model::{
    Command, ConvId, Message, MessageBody, MsgId, Quote, RichText, State, StickerInfo, Timestamp,
};

pub use action::{ComposerAction, Features, PastedImage};
pub use draft::Draft;
use draft::{SyncOutcome, Toggle};
pub use sheet_paste::{set_mode as set_sheet_paste, take_remembered as take_sheet_paste};
use suggest::{Candidate, TriggerKind};

use crate::components::icon_button::IconButton;
use crate::input_mode;
use crate::layout::HeightClass;
use crate::model::ModelCore;
use crate::tokens::{radius, size, space};

/// Turns the sticker suggestions above the input on or off (a preference in Settings).
pub fn set_sticker_suggest(ctx: &egui::Context, on: bool) {
    sticker_suggest::set_enabled(ctx, on);
}

fn suggest_mentions_id() -> egui::Id {
    egui::Id::unique("zalor-suggest-mentions")
}

/// The "Suggest mentions" setting, handed in by the app each frame (on by default).
pub fn set_suggest_mentions(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(suggest_mentions_id(), on));
}

fn suggest_mentions(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(suggest_mentions_id()))
        .unwrap_or(true)
}

/// Something the composer needs loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Members(ConvId),
    StickerPacks,
    StickerPack(u64),
    SearchStickers(String),
    /// Stickers for the text typed in the input (`sticker_suggest`).
    SuggestStickers(String),
    /// The name and size of a sticker pack (the pack dialog).
    StickerPackInfo(u64),
    QuickMessages,
    /// The GIF tab opened: failed lists may be asked for again.
    GifTabOpened,
    /// The first page of trending GIFs (once).
    GifTrending,
    GifMoreTrending,
    /// The search box holds this text.
    GifSearch(String),
    GifMoreResults,
    /// The sticker store's packs.
    StickerStore,
    /// Add, remove or move one of the account's sticker packs.
    EditPacks(zalor_model::sticker::PackEdit),
    /// Add (`true`) or remove a favourite sticker.
    Favorite(Box<StickerInfo>, bool),
}

/// What the composer asks the app for.
#[derive(Clone, PartialEq)]
pub enum ComposerOutput {
    /// Send the draft (formatted text and/or a reply).
    Send {
        text: RichText,
        quote: Option<Quote>,
    },
    Sticker(StickerInfo, zalor_model::StickerSource),
    /// A GIF picked in the panel's GIF tab.
    Gif(zalor_model::GifItem),
    Action(ComposerAction),
    Request(Request),
    /// A command to dispatch as is (an upload chip's cancel).
    Dispatch(Command),
    /// `conv`'s unsent text changed (`None`: it is empty now, e.g. after a send): the model
    /// saves it ([`zalor_model::drafts`]).
    Draft {
        conv: ConvId,
        draft: Option<(RichText, Option<Quote>)>,
    },
    /// A quick-message manager action.
    Quick(quick_manager::QuickAction),
    /// The draft changed to `text` (`pasted`: by a paste; `has_quote`: a reply is pending):
    /// look for a link to preview.
    LinkText {
        text: String,
        pasted: bool,
        has_quote: bool,
    },
    /// The link card's X.
    CloseLink,
    /// Mark the next message important or urgent (`None`: take the mark off).
    Urgency(Option<zalor_model::Urgency>),
    /// Send a recorded voice message (MP3).
    Voice(zalor_audio::Recorded),
}

zalo_redact::redacted_debug!(
    enum ComposerOutput {
        Send,
        Sticker,
        Action,
        Request,
        Draft,
        LinkText,
        CloseLink,
        Urgency,
        Voice,
    },
    nested {
        Gif,
        Dispatch,
        Quick
    }
);

/// Runs `out` for conversation `conv` on the model; toolbar actions go to `features`. Returns a
/// notice to show under the composer.
pub fn apply(
    core: &mut ModelCore,
    conv: &ConvId,
    out: ComposerOutput,
    now: Timestamp,
    features: &mut Features<'_>,
) -> Option<String> {
    let command = match out {
        ComposerOutput::Send { text, quote } => {
            // A marked message goes as text, without a link card.
            let (marked, notice) = urgency::send(core, conv, &text, quote.as_ref(), now);
            if !marked {
                // A ready link card turns the send into a link message.
                let commands = core.state_mut().send_with_link(conv, text, quote, now);
                core.dispatch_all(commands);
            }
            return notice;
        }
        ComposerOutput::Urgency(mark) => {
            core.state_mut().toggle_urgency(conv, mark);
            None
        }
        ComposerOutput::LinkText {
            text,
            pasted,
            has_quote,
        } => core
            .state_mut()
            .link_text_changed(conv, &text, pasted, has_quote),
        ComposerOutput::CloseLink => {
            core.state_mut().close_link_preview(conv);
            None
        }
        ComposerOutput::Sticker(s, source) => core.state_mut().send_sticker(conv, s, source, now),
        ComposerOutput::Gif(g) => core.state_mut().send_gif(conv, g, now),
        ComposerOutput::Action(a) => return action::handle(core, conv, a, features),
        ComposerOutput::Dispatch(command) => Some(command),
        ComposerOutput::Quick(quick_manager::QuickAction::Save { id, keyword, text }) => {
            core.state_mut().save_quick_message(id, &keyword, &text)
        }
        ComposerOutput::Quick(quick_manager::QuickAction::Delete(id)) => {
            core.state_mut().delete_quick_message(id)
        }
        ComposerOutput::Draft { conv, draft } => core.state_mut().save_draft(&conv, draft, now),
        ComposerOutput::Voice(r) => {
            let ms = u32::try_from(r.duration_ms).unwrap_or(u32::MAX);
            core.state_mut().send_voice(conv, r.mp3, ms, now)
        }
        ComposerOutput::Request(r) => {
            let s = core.state_mut();
            match r {
                Request::Members(c) => s.request_group_members(&c),
                Request::StickerPacks => s.request_sticker_packs(),
                Request::StickerPack(p) => s.request_sticker_pack(p),
                Request::SearchStickers(k) => s.search_stickers(&k),
                Request::StickerPackInfo(id) => s.request_sticker_pack_info(id),
                Request::SuggestStickers(text) => {
                    let commands = s.suggest_stickers_for(&text);
                    core.dispatch_all(commands);
                    return None;
                }
                Request::QuickMessages => s.request_quick_messages(),
                Request::GifTabOpened => {
                    s.gif_tab_opened();
                    None
                }
                Request::GifTrending => s.request_gif_trending(),
                Request::GifMoreTrending => s.more_gif_trending(),
                Request::GifSearch(text) => s.search_gifs(&text),
                Request::GifMoreResults => s.more_gif_results(),
                Request::StickerStore => s.request_sticker_store(),
                Request::EditPacks(edit) => s.edit_sticker_packs(edit),
                Request::Favorite(sticker, on) => s.set_favorite_sticker(&sticker, on),
            }
        }
    };
    core.dispatch_all(command);
    None
}

/// The client message type of a quoted body (PCUI `CLI_MSG_TYPE_*`).
fn quote_type(body: &MessageBody) -> i64 {
    use zalor_model::AttachmentKind;
    match body {
        MessageBody::Attachment(a) => match a.kind {
            AttachmentKind::Image { .. } => 32,
            AttachmentKind::Gif { .. } => 49,
            AttachmentKind::Voice => 31,
            AttachmentKind::Video { .. } => 44,
            AttachmentKind::File => 46,
        },
        MessageBody::Sticker(_) => 36,
        MessageBody::Contact(_) => 38,
        MessageBody::Link(_) => 40,
        MessageBody::Location(_) => 43,
        _ => 1,
    }
}

/// The reply quote for message `m`. `None` when it is not on the server yet.
pub fn quote_of(m: &Message) -> Option<Quote> {
    let msg: MsgId = m.server_id.clone()?;
    let text = m.body.text().unwrap_or_default().to_owned();
    Some(Quote {
        msg,
        cli_msg_id: m.local_id.map_or(0, |l| l.0),
        owner: m.sender.clone(),
        ts: m.ts,
        msg_type: quote_type(&m.body),
        preview: crate::call_text::localize(&m.body.preview_text()),
        text,
        partial: None,
    })
}

/// The composer's widget id. It is the same for every conversation: the IME note
/// (docs/ui-reference.md §3.1) asks for one persistent id so that refocusing does not reset a
/// composition.
pub fn input_id() -> Id {
    Id::unique("zalor-composer")
}

/// Base font size of the input.
const FONT: f32 = 15.0;
/// The input row's height with one line; it grows to [`MAX_LINES`] lines when typing more.
const INPUT_HEIGHT: f32 = 50.0;
/// Padding above the input's text: with a 15 px font it puts the first baseline about 27 px into
/// the row.
const INPUT_PAD_TOP: i8 = 17;
/// Padding below the input's text.
const INPUT_PAD_BOTTOM: i8 = 7;
/// Lines the input shows before it scrolls, and in a short window.
const MAX_LINES: f32 = 6.0;
const MAX_LINES_SHORT: f32 = 3.0;
/// Right of the send button, with a mouse and under a finger.
const SEND_MARGIN: (f32, f32) = (13.0, space::S);

fn voice_request_id() -> egui::Id {
    egui::Id::unique("zalor-voice-request")
}

/// Starts recording a voice message for `conv` when its composer is next drawn.
pub(crate) fn request_voice(ctx: &egui::Context, conv: ConvId) {
    ctx.data_mut(|d| d.insert_temp(voice_request_id(), conv));
}

/// What the microphone button's click led to.
fn voice_started(
    shown: &mut bool,
    notice: &mut Option<String>,
    started: Result<(), zalor_audio::RecordError>,
) {
    // The bar comes with the next frame: this one must not count as not showing it.
    *shown |= started.is_ok();
    *notice = started.err().map(|e| crate::voice_rec::error_text(&e));
}

/// A list the composer has open over the message box, as Back closes it.
enum OpenPicker {
    /// `@` or `/` suggestions, for the trigger starting here.
    Trigger(usize),
    /// The `@gif` / `@sticker` results.
    Command,
    /// The stickers suggested for this text.
    Stickers(String),
}

#[derive(Default)]
pub struct Composer {
    /// The list drawn last frame, and its conversation.
    picker: Option<(ConvId, OpenPicker)>,
    drafts: HashMap<ConvId, Draft>,
    /// The recording bar was drawn ([`Composer::take_recording_shown`]).
    recording_shown: bool,
    emoji: crate::emoji_picker::Picker,
    stickers: stickers::StickerPanel,
    sticker_suggest: sticker_suggest::StickerSuggest,
    /// The format bar is open.
    format: bool,
    /// The highlighted suggestion.
    suggestion: usize,
    /// Escape closed the suggestions for the trigger starting here.
    dismissed: Option<usize>,
    notice: Option<String>,
    /// The voice message being recorded, if any.
    voice: crate::voice_rec::VoiceRecorder,
    /// The selection after the last frame, to notice caret moves.
    last_sel: Option<Range<usize>>,
    /// The selection the input had when it was last typed in. A button or menu takes the focus,
    /// and the text edit then drops the selection they are meant to act on.
    held: Option<(ConvId, Range<usize>)>,
    next_image: u64,
    /// The choice between the text and the picture of pasted cells ([`sheet_paste`]).
    sheet: sheet_paste::State,
    /// Keeps the drafts and the model's saved ones in step ([`persist`]).
    persist: persist::Persist,
    /// The quick-message manager ([`quick_manager`]).
    quick_manager: quick_manager::Manager,
    /// The `@gif` / `@sticker` results ([`command`]).
    command: command::CommandStrip,
    /// Escape left the command in the draft.
    command_dismissed: bool,
    /// The text each conversation's link preview last saw.
    link_seen: HashMap<ConvId, String>,
}

fn prefill_id() -> egui::Id {
    egui::Id::unique("zalor-composer-prefill")
}

/// Types `text` into `conv`'s composer the next time it is shown, if it is empty. Nothing is sent.
pub fn request_prefill(ctx: &egui::Context, conv: ConvId, text: String) {
    ctx.data_mut(|d| d.insert_temp(prefill_id(), (conv, text)));
    ctx.memory_mut(|m| m.request_focus(input_id()));
}

fn apply_prefill(ctx: &egui::Context, conv: &ConvId, draft: &mut Draft) {
    let pending: Option<(ConvId, String)> = ctx.data(|d| d.get_temp(prefill_id()));
    if let Some((_, text)) = pending.filter(|(c, _)| c == conv) {
        ctx.data_mut(|d| d.remove_temp::<(ConvId, String)>(prefill_id()));
        if draft.text.is_empty() {
            draft.replace(0..0, &text);
        }
    }
}

impl Composer {
    /// Replies to `quote` from `conv`'s composer.
    pub fn set_quote(&mut self, ctx: &egui::Context, conv: &ConvId, quote: Quote) {
        self.drafts.entry(conv.clone()).or_default().quote = Some(quote);
        ctx.memory_mut(|m| m.request_focus(input_id()));
    }

    /// Shows `text` under the composer until the next send.
    pub fn set_notice(&mut self, text: String) {
        self.notice = Some(text);
    }

    /// A recording without a microphone.
    #[cfg(test)]
    pub(crate) fn record_for_test(&mut self, conv: &ConvId) {
        let capture = zalor_audio::Capture::new(16_000);
        capture.push(&vec![0.2; 32_000], 1);
        self.voice
            .start_with(conv, zalor_audio::Recorder::new(capture, Box::new(())));
    }

    /// Ends the recording and plays its preview, without a speaker.
    #[cfg(test)]
    pub(crate) fn play_preview_for_test(&mut self) {
        self.voice.play_preview_for_test();
    }

    /// Whether a suggestion list or command results show over `conv`'s message box.
    pub fn picker_open(&self, conv: &ConvId) -> bool {
        self.picker.as_ref().is_some_and(|(c, _)| c == conv)
    }

    /// Closes that list, as Escape does; the typed text stays.
    pub fn close_picker(&mut self) {
        match self.picker.take() {
            Some((_, OpenPicker::Trigger(start))) => self.dismissed = Some(start),
            Some((_, OpenPicker::Command)) => {
                self.command_dismissed = true;
                // Or the same `@` would now list members.
                self.dismissed = Some(0);
            }
            Some((_, OpenPicker::Stickers(text))) => self.sticker_suggest.hide(&text),
            None => {}
        }
    }

    /// Whether a voice message for `conv` is being recorded or previewed.
    pub fn is_recording(&self, conv: &ConvId) -> bool {
        self.voice.is_active(conv)
    }

    /// Asks before discarding that recording.
    pub fn ask_discard_recording(&mut self) {
        self.voice.ask_discard();
    }

    /// The microphone button's click opened the microphone, without one.
    #[cfg(test)]
    pub(crate) fn click_record_for_test(&mut self, conv: &ConvId) {
        self.record_for_test(conv);
        voice_started(&mut self.recording_shown, &mut self.notice, Ok(()));
    }

    /// Whether the microphone is on.
    pub fn mic_live(&self) -> bool {
        self.voice.is_live()
    }

    /// Whether there is a recording (live or kept) in any conversation.
    pub fn has_recording(&self) -> bool {
        self.voice.is_recording()
    }

    /// Whether "discard the recording?" is open.
    pub fn asking_discard(&self) -> bool {
        self.voice.is_asking()
    }

    /// Whether the recording needs its bar on screen: the microphone is on, its preview plays
    /// or "discard?" is open.
    pub fn recording_needs_bar(&self) -> bool {
        self.voice.needs_the_bar()
    }

    /// Releases the microphone, keeping the recording.
    pub fn hold_recording(&mut self) {
        self.voice.hold();
    }

    /// Drops the recording, whoever it belongs to (sign-out).
    pub fn drop_recording(&mut self) {
        self.voice.cancel();
    }

    /// Whether the recording bar was drawn since the last call.
    pub fn take_recording_shown(&mut self) -> bool {
        std::mem::take(&mut self.recording_shown)
    }

    /// Draws the composer for `conv`.
    #[allow(clippy::too_many_lines)] // one pass: keys, chips, toolbar, input, popup, send
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<ComposerOutput> {
        let mut out = Vec::new();
        self.picker = None;
        let group = state
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group);
        if group {
            out.push(ComposerOutput::Request(Request::Members(conv.clone())));
            if !state.may(conv, Action::SendMessage) {
                // Only the owner and admins send here: the official composer gives way to a
                // notice (`STR_LOCK_SEND_MESSAGE_MESSAGE_FULL`).
                send_locked(ui);
                return out;
            }
        }
        // A recording belongs to the conversation it started in: elsewhere the microphone is
        // released, and the recording waits there.
        if self.voice.is_live() && !self.voice.is_active(conv) {
            self.voice.hold();
        }
        if self.voice.is_active(conv) {
            self.recording_shown = true;
            match self.voice.show(ui) {
                crate::voice_rec::Outcome::Recording => {}
                crate::voice_rec::Outcome::Send(r) => out.push(ComposerOutput::Voice(r)),
                crate::voice_rec::Outcome::Dropped(why) => self.notice = why,
            }
            if let Some(text) = self.notice.clone() {
                ui.label(egui::RichText::new(text).small());
            }
            return out;
        }
        let id = input_id();
        let ctx = ui.ctx().clone();
        self.persist.fill(&mut self.drafts, state, conv);
        let draft = self.drafts.entry(conv.clone()).or_default();
        if state.drafts_loaded() {
            apply_prefill(&ctx, conv, draft);
        }
        let focused = ui.memory(|m| m.has_focus(id));
        let te = TextEditState::load(&ctx, id);
        let composing = te.as_ref().is_some_and(|s| s.preedit().is_some());
        let n = draft.text.chars().count();
        let sel = te
            .as_ref()
            .and_then(|s| s.cursor.char_range())
            .map_or(n..n, |r| {
                let [a, b] = r.sorted_cursors();
                a.index.0.min(n)..b.index.0.min(n)
            });
        if self.last_sel.as_ref().is_some_and(|l| *l != sel) {
            draft.caret_moved();
        }
        if focused {
            self.held = Some((conv.clone(), sel.clone()));
        }
        // What the toolbar, its menus and the format bar act on.
        let target = match &self.held {
            Some((c, held)) if !focused && c == conv => held.start.min(n)..held.end.min(n),
            _ => sel.clone(),
        };
        let format_was_open = self.format;

        // Suggestions for what the caret is typing.
        let raw = (focused && !composing && sel.is_empty())
            .then(|| suggest::trigger(&draft.text, sel.end, draft.mentions(), group))
            .flatten()
            .filter(|t| t.kind != TriggerKind::Mention || suggest_mentions(ui.ctx()));
        if raw.is_none() {
            self.dismissed = None;
        }
        let mut cmd = command::parse(&draft.text).map(|(k, q)| (k, q.to_owned()));
        if cmd.is_none() {
            self.command_dismissed = false;
        } else if self.command_dismissed {
            cmd = None;
        }
        let trig = raw
            .filter(|t| self.dismissed != Some(t.range.start))
            .filter(|_| cmd.is_none());
        let candidates: Vec<Candidate> = match &trig {
            Some(t) if t.kind == TriggerKind::Mention => {
                let mut list = if t.range.start == 0 {
                    command::candidates(&t.query)
                } else {
                    Vec::new()
                };
                if group {
                    list.extend(suggest::mention_candidates(state, conv, &t.query));
                }
                list
            }
            Some(t) => {
                out.push(ComposerOutput::Request(Request::QuickMessages));
                suggest::quick_candidates(state, &t.query)
            }
            None => Vec::new(),
        };
        self.suggestion = self.suggestion.min(candidates.len().saturating_sub(1));

        // Stickers for the typed text (sticker_suggest.rs): Tab, Enter and Escape are its too.
        let shown = if trig.is_none() && cmd.is_none() {
            self.sticker_suggest
                .update(&ctx, state, &draft.text, &mut out)
        } else {
            None
        };
        let suggest_pick = match &shown {
            Some(shown) if focused && !composing => {
                self.sticker_suggest.keys(ui, &draft.text, shown)
            }
            _ => None,
        };

        // Keys the text edit must not see.
        let mut send = false;
        let mut command_enter = false;
        let mut accept = None;
        let sheet_mode = sheet_paste::mode(&ctx);
        let mut new_caret = self.sheet.show(&ctx, conv, draft, &mut self.next_image);
        let enter_sends = crate::chat_prefs::get(&ctx).enter_sends;
        if focused && !composing {
            ui.input_mut(|i| {
                if let Some(image) = self.sheet.intercept(i, sheet_mode, conv, &sel) {
                    self.next_image += 1;
                    draft.attachments.push(PastedImage {
                        id: self.next_image,
                        image,
                    });
                }
                if trig.is_some() && !candidates.is_empty() {
                    if take_key(i, Modifiers::NONE, Key::ArrowDown) {
                        self.suggestion = (self.suggestion + 1) % candidates.len();
                    }
                    if take_key(i, Modifiers::NONE, Key::ArrowUp) {
                        self.suggestion =
                            (self.suggestion + candidates.len() - 1) % candidates.len();
                    }
                    if take_key(i, Modifiers::NONE, Key::Enter)
                        || take_key(i, Modifiers::NONE, Key::Tab)
                    {
                        accept = Some(self.suggestion);
                    }
                }
                if let Some(t) = &trig
                    && take_key(i, Modifiers::NONE, Key::Escape)
                {
                    self.dismissed = Some(t.range.start);
                }
                if cmd.is_some() && take_key(i, Modifiers::NONE, Key::Escape) {
                    self.command_dismissed = true;
                }
                // With "Enter sends" off, Enter is the text edit's new line and Ctrl+Enter
                // sends.
                let send_key = if enter_sends || cmd.is_some() {
                    Modifiers::NONE
                } else {
                    Modifiers::COMMAND
                };
                if accept.is_none() && take_key(i, send_key, Key::Enter) {
                    // In a command Enter picks a result; the command itself is not sent.
                    if cmd.is_some() {
                        command_enter = true;
                    } else {
                        send = true;
                    }
                }
                let undo_redo = if take_key(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || take_key(i, Modifiers::COMMAND, Key::Y)
                {
                    Some(draft.redo())
                } else if take_key(i, Modifiers::COMMAND, Key::Z) {
                    Some(draft.undo())
                } else {
                    None
                };
                if undo_redo == Some(true) {
                    let end = draft.text.chars().count();
                    new_caret = Some(end);
                }
                for (key, what) in [
                    (Key::B, Toggle::Bold),
                    (Key::I, Toggle::Italic),
                    (Key::U, Toggle::Underline),
                ] {
                    if take_key(i, Modifiers::COMMAND, key) {
                        draft.toggle(sel.clone(), what);
                    }
                }
                let on_list = draft.list_of(&sel).is_some()
                    || draft
                        .line_styles()
                        .get(draft.lines_of(&sel).start)
                        .is_some_and(|l| l.indent > 0);
                if (self.format || on_list) && accept.is_none() {
                    if take_key(i, Modifiers::SHIFT, Key::Tab) {
                        draft.indent(&sel, -1);
                    } else if take_key(i, Modifiers::NONE, Key::Tab) {
                        draft.indent(&sel, 1);
                    }
                }
                for e in &i.events {
                    if let egui::Event::PasteImage(image) = e {
                        self.next_image += 1;
                        draft.attachments.push(PastedImage {
                            id: self.next_image,
                            image: Arc::clone(image),
                        });
                    }
                }
            });
        }
        if let (Some(k), Some(t)) = (accept, &trig)
            && let Some(c) = candidates.get(k)
        {
            new_caret = Some(match t.kind {
                TriggerKind::Mention if c.id.starts_with("cmd_") => {
                    draft.replace(t.range.clone(), &format!("@{} ", c.name))
                }
                TriggerKind::Mention => {
                    draft.insert_mention(t.range.clone(), &c.name, &c.id, c.kind)
                }
                TriggerKind::Quick => draft.replace(t.range.clone(), &c.detail),
            });
        }

        let p = crate::theme::palette(ui);
        quote_chip(ui, state, draft);
        urgency::chip(ui, state, conv, &mut out);
        if link_preview::show(ui, state, conv) {
            out.push(ComposerOutput::CloseLink);
        }
        if let Some(edit) = attachment_chips(ui, draft) {
            out.push(ComposerOutput::Action(edit));
        }
        // Uploads in flight (photos, files, screenshots), with their cancel buttons.
        if let Some(cancel) = crate::attach::chips(ui, state, conv) {
            out.push(ComposerOutput::Dispatch(cancel));
        }
        let mut actions = Vec::new();
        let mut sticker = None;
        let mut quick_pick = None;
        let mut manage_quick = false;
        let mut emoji: Option<String> = None;
        let mut record = false;
        toolbar::Toolbar {
            format_open: &mut self.format,
            stickers: &mut self.stickers,
            picker: &mut self.emoji,
            emoji: &mut emoji,
            actions: &mut actions,
            sticker: &mut sticker,
            out: &mut out,
            quick_pick: &mut quick_pick,
            manage_quick: &mut manage_quick,
            record: &mut record,
        }
        .show(ui, state, conv, group);
        if manage_quick {
            self.quick_manager.open(state);
            quick_manager::request(&mut out);
        }
        // "Voice message" on the bar of an unanswered call.
        let asked = ui
            .ctx()
            .data_mut(|d| d.get_temp::<ConvId>(voice_request_id()));
        if asked.as_ref() == Some(conv) {
            ui.ctx()
                .data_mut(|d| d.remove::<ConvId>(voice_request_id()));
            record = true;
        }
        if record {
            // The toolbar's microphone button: open the microphone (the official client has no
            // recorder; docs/re/message-actions.md §8).
            let started = self.voice.start(conv);
            voice_started(&mut self.recording_shown, &mut self.notice, started);
        }
        if let Some(text) = quick_pick {
            new_caret = Some(draft.replace(target.clone(), &text));
        }
        // The focus goes back after the input is drawn: before, the input takes this frame's
        // click as one elsewhere and gives it up again.
        let formatted = self.format && format::bar(ui, draft, &target);
        // Opening the bar over a selection keeps the selection too.
        let opened = self.format && !format_was_open && !target.is_empty();

        // The input row.
        let suggesting = trig.is_some() || cmd.is_some();
        let old = draft.text.clone();
        let mut like = false;
        let mut input_rect = ui.available_rect_before_wrap();
        ui.horizontal(|ui| {
            // Right of the input: the emoji and the like (or send) button, `space::XS` apart.
            let side = input_mode::target(ui.ctx(), size::CONTROL);
            let margin = if input_mode::is_touch(ui.ctx()) {
                SEND_MARGIN.1
            } else {
                SEND_MARGIN.0
            };
            let buttons = 2.0 * side + space::XS + margin + space::M;
            let max_lines = match HeightClass::for_height(ui.ctx().content_rect().height()) {
                HeightClass::Short => MAX_LINES_SHORT,
                HeightClass::Regular => MAX_LINES,
            };
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(10.0);
            let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
            let styles = draft.styles().to_vec();
            let lines = draft.line_styles().to_vec();
            let mentions = draft.mentions().to_vec();
            let dark = ui.visuals().dark_mode;
            let conv_name = state.conversation(conv).map_or("", |c| c.name.as_str());
            // A conversation with disappearing messages says so (`STR_SEND_TTL_TO`).
            let hint = if state.conv_ttl(conv) > 0 {
                t("vanish.send_to").to_owned()
            } else {
                tf(
                    if group {
                        "composer.hint_mention"
                    } else {
                        "composer.hint"
                    },
                    &[("name", conv_name)],
                )
            };
            let output = egui::ScrollArea::vertical()
                .id_salt("zalor-composer-scroll")
                .content_margin(egui::Margin::ZERO)
                .min_scrolled_height(INPUT_HEIGHT)
                .max_height(max_lines * row_height + f32::from(INPUT_PAD_TOP + INPUT_PAD_BOTTOM))
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, wrap: f32| {
                        let job = styled::editor_job(
                            buf.as_str(),
                            &styles,
                            &lines,
                            &mentions,
                            FONT,
                            p.text,
                            dark,
                            wrap,
                        );
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    TextEdit::multiline(&mut draft.text)
                        .id(id)
                        .hint_text(hint)
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: 4,
                            right: 4,
                            top: INPUT_PAD_TOP,
                            bottom: INPUT_PAD_BOTTOM,
                        }))
                        .min_size(egui::vec2(0.0, INPUT_HEIGHT))
                        .font(crate::theme::regular(FONT))
                        .desired_rows(1)
                        .event_filter(egui::EventFilter {
                            tab: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            // Escape closes the suggestions instead of leaving the input.
                            escape: suggesting || shown.is_some(),
                        })
                        .desired_width(ui.available_width() - buttons)
                        .layouter(&mut layouter)
                        .show(ui)
                })
                .inner;
            crate::keyboard::set(&output.response, crate::keyboard::Kind::Message);
            crate::emoji_art::paint(ui.painter(), &output.galley, output.galley_pos, p.text);
            styled::paint_markers(
                ui.painter(),
                &output.galley,
                output.galley_pos,
                &lines,
                FONT,
                p.text_secondary,
            );
            input_rect = output.response.rect;
            // Centred in the first line's row; they stay at the bottom as the input grows.
            let row = ui.min_rect();
            // The message field has no box, and is focused most of the time: in place of the
            // fields' ring, the rule above it takes the accent colour.
            if output.response.has_focus() {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    row.min.y - 0.5,
                    egui::Stroke::new(1.0, p.primary),
                );
            }
            let strip = egui::Rect::from_min_max(
                egui::pos2(ui.max_rect().right() - buttons, row.min.y),
                egui::pos2(
                    ui.max_rect().right() - margin,
                    row.max.y - (INPUT_HEIGHT - side) / 2.0,
                ),
            );
            let mut strip_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(strip)
                    .layout(egui::Layout::right_to_left(egui::Align::Max)),
            );
            let ui = &mut strip_ui;
            ui.spacing_mut().item_spacing.x = space::XS;
            let empty = draft.is_empty();
            let liked = if empty {
                like_button(ui, t("composer.like"))
            } else {
                IconButton::new(crate::icons::PAPER_PLANE_RIGHT, t("composer.send_tip"))
                    .color(Some(p.primary))
                    .show(ui)
            };
            if liked.clicked() {
                if empty {
                    like = true;
                } else if cmd.is_some() {
                    command_enter = true;
                } else {
                    send = true;
                }
                output.response.request_focus();
            }
            let button = IconButton::new(crate::icons::SMILEY, t("composer.emoji"))
                .thin(25.0)
                .show(ui);
            if button.clicked() {
                self.emoji.tab = crate::emoji_picker::Tab::Emoji;
            }
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .align(egui::RectAlign::TOP_END)
                .show(|ui| {
                    let chosen = panel::show(ui, &mut self.emoji, &mut self.stickers, state);
                    out.extend(chosen.requests.into_iter().map(ComposerOutput::Request));
                    if chosen.sticker.is_some() {
                        sticker = chosen.sticker;
                        ui.close();
                    }
                    if let Some(g) = chosen.gif {
                        out.push(ComposerOutput::Gif(g));
                        ui.close();
                    }
                    if chosen.emoji.is_some() {
                        emoji = chosen.emoji;
                    }
                });
        });

        if formatted || opened {
            let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
            s.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(target.start),
                CCursor::new(target.end),
            )));
            s.store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }

        // Bring styles and mentions in step with what the text edit did.
        if let SyncOutcome::Rewritten { cursor } = draft.sync(&old) {
            new_caret = Some(cursor);
        }
        if let Some(e) = emoji {
            let at = TextEditState::load(&ctx, id)
                .and_then(|s| s.cursor.char_range())
                .map_or(draft.text.chars().count(), |r| r.primary.index.0);
            let e = spaced(&draft.text, at, &e);
            new_caret = Some(draft.replace(at..at, &e));
        }
        if let Some(caret) = new_caret {
            let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
            s.cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
            s.store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        self.last_sel = TextEditState::load(&ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| {
                let [a, b] = r.sorted_cursors();
                a.index.0..b.index.0
            });

        // The suggestion popup above the input.
        if let Some(trigger) = &trig
            && accept.is_none()
        {
            let title = match trigger.kind {
                TriggerKind::Mention => t("composer.mention"),
                TriggerKind::Quick => t("composer.quick_messages"),
            };
            let width = input_rect.width().clamp(220.0, 360.0);
            if let Some(k) = suggest::popup(
                ui,
                state,
                input_rect.left_top(),
                width,
                title,
                &candidates,
                &mut self.suggestion,
            ) && let Some(c) = candidates.get(k)
            {
                let caret = match trigger.kind {
                    TriggerKind::Mention if c.id.starts_with("cmd_") => {
                        draft.replace(trigger.range.clone(), &format!("@{} ", c.name))
                    }
                    TriggerKind::Mention => {
                        draft.insert_mention(trigger.range.clone(), &c.name, &c.id, c.kind)
                    }
                    TriggerKind::Quick => draft.replace(trigger.range.clone(), &c.detail),
                };
                let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
                s.cursor
                    .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
                s.store(&ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }

        if let Some((kind, query)) = &cmd {
            let mut requests = Vec::new();
            let pick = self.command.show(
                ui,
                state,
                conv,
                input_rect,
                (*kind, query),
                command_enter,
                &mut requests,
            );
            out.extend(requests.into_iter().map(ComposerOutput::Request));
            if let Some(pick) = pick {
                match pick {
                    command::Pick::Gif(g) => out.push(ComposerOutput::Gif(g)),
                    command::Pick::Sticker(s) => sticker = Some(s),
                }
                let n = draft.text.chars().count();
                draft.replace(0..n, "");
            }
        }

        if let Some(shown) = &shown {
            let clicked = self.sticker_suggest.show(ui, state, input_rect, shown);
            if let Some(s) = clicked.or(suggest_pick) {
                // Sending a suggestion clears the input (`_clearBoxChatAndClosePopup`).
                self.stickers.suggested(&shown.keyword);
                sticker = Some(s);
                let n = draft.text.chars().count();
                draft.replace(0..n, "");
            }
        }

        let picker = if let Some(t) = &trig {
            Some(OpenPicker::Trigger(t.range.start))
        } else if cmd.is_some() {
            Some(OpenPicker::Command)
        } else {
            shown.map(|_| OpenPicker::Stickers(draft.text.clone()))
        };
        self.picker = picker.map(|p| (conv.clone(), p));

        if let Some(text) = self.notice.clone() {
            let text = egui::RichText::new(text).small().color(p.text_secondary);
            chip_row(ui, |ui| {
                if close_button(ui, t("common.close")) {
                    self.notice = None;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(space::M);
                    ui.add(egui::Label::new(text).wrap());
                });
            });
        }

        self.quick_manager.show(ui, state, &mut out);
        // Tell the link preview when the text changed (a paste is a change with a paste event).
        if self.link_seen.get(conv).map_or("", String::as_str) != draft.text {
            let pasted = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            self.link_seen.insert(conv.clone(), draft.text.clone());
            out.push(ComposerOutput::LinkText {
                text: draft.text.clone(),
                pasted,
                has_quote: draft.quote.is_some(),
            });
        }
        out.extend(actions.into_iter().map(ComposerOutput::Action));
        if let Some(s) = sticker {
            out.push(ComposerOutput::Sticker(s, self.stickers.take_source()));
        }
        if like {
            out.push(ComposerOutput::Send {
                text: RichText::plain("👍"),
                quote: draft.quote.take(),
            });
        } else if send && !draft.is_empty() {
            let (text, quote, images) = draft.take();
            self.notice = None;
            self.last_sel = None;
            self.held = None;
            if !text.text.trim().is_empty() {
                out.push(ComposerOutput::Send { text, quote });
            }
            if !images.is_empty() {
                out.push(ComposerOutput::Action(ComposerAction::SendImages(images)));
            }
        }
        let now = ui.input(|i| i.time);
        self.persist.track(&ctx, &self.drafts, conv, now, &mut out);
        out
    }
}

/// What to insert at char index `at` of `text` for the picked `emoji`. One of Zalo's text codes
/// (`:d`) only counts as an emoticon when whitespace or the text's ends surround it, so it gets
/// spaces from its neighbours; a Unicode emoji goes in as it is.
fn spaced(text: &str, at: usize, emoji: &str) -> String {
    if !emoji.is_ascii() {
        return emoji.to_owned();
    }
    let before = at.checked_sub(1).and_then(|i| text.chars().nth(i));
    let after = text.chars().nth(at);
    let lead = if before.is_some_and(|c| !c.is_whitespace()) {
        " "
    } else {
        ""
    };
    let trail = if after.is_none_or(|c| !c.is_whitespace()) {
        " "
    } else {
        ""
    };
    format!("{lead}{emoji}{trail}")
}

/// Takes a key press with exactly `modifiers` out of this frame's events. Unlike
/// `InputState::consume_key`, Shift must match too, so Shift+Enter is not taken for Enter.
fn take_key(i: &mut egui::InputState, modifiers: Modifiers, key: Key) -> bool {
    let mut hit = false;
    i.events.retain(|e| match e {
        egui::Event::Key {
            key: k,
            pressed: true,
            modifiers: m,
            ..
        } if !hit && *k == key && m.matches_exact(modifiers) => {
            hit = true;
            false
        }
        _ => true,
    });
    hit
}

/// The side of a chip's close button with a mouse.
const CHIP_BUTTON: f32 = 24.0;

/// The close button of a chip or notice; whether it was clicked.
fn close_button(ui: &mut Ui, hint: &str) -> bool {
    IconButton::new(crate::icons::X, hint)
        .size(CHIP_BUTTON)
        .show(ui)
        .clicked()
}

/// A line under the input, laid out from the right.
fn chip_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let height = input_mode::target(ui.ctx(), CHIP_BUTTON);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::right_to_left(egui::Align::Center),
        add,
    );
}

/// The reply chip: who and what is quoted, with a close button.
fn quote_chip(ui: &mut Ui, state: &State, draft: &mut Draft) {
    let Some(q) = &draft.quote else {
        return;
    };
    let p = crate::theme::palette(ui);
    let mut close = false;
    crate::widgets::chip_inset().show(ui, |ui| {
        egui::Frame::new()
            .fill(p.page_bg)
            .corner_radius(radius::CONTROL)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(icons::QUOTES)
                            .color(p.primary)
                            .size(16.0),
                    );
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(tf(
                                "composer.reply_to",
                                &[("name", state.display_name(&q.owner))],
                            ))
                            .small()
                            .strong(),
                        );
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            q.preview.clone(),
                            crate::theme::regular(13.0),
                            p.text_secondary,
                        );
                        let button = input_mode::target(ui.ctx(), CHIP_BUTTON);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                            (ui.available_width() - button - space::L).max(60.0),
                        );
                        ui.label(job);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if close_button(ui, t("composer.cancel_reply")) {
                            close = true;
                        }
                    });
                });
            });
    });
    if close {
        draft.quote = None;
    }
}

/// Pasted images waiting to be sent, each with a remove button.
fn attachment_chips(ui: &mut Ui, draft: &mut Draft) -> Option<ComposerAction> {
    if draft.attachments.is_empty() {
        return None;
    }
    // What the editor finished since the last pass.
    for a in &mut draft.attachments {
        if let Some(image) = crate::attach::take_edited(ui.ctx(), a.id) {
            a.image = image;
        }
    }
    let mut remove = None;
    let mut edit = None;
    crate::widgets::chip_inset().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for a in &draft.attachments {
                let [w, h] = a.image.size;
                let label = format!(
                    "{} {}",
                    crate::icons::IMAGE,
                    tf(
                        "composer.pasted_image",
                        &[("w", &w.to_string()), ("h", &h.to_string())]
                    )
                );
                ui.group(|ui| {
                    if ui
                        .add(egui::Label::new(label).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(t("editor.edit"))
                        .clicked()
                    {
                        edit = Some(ComposerAction::EditPasted(a.clone()));
                    }
                    if close_button(ui, t("common.remove")) {
                        remove = Some(a.id);
                    }
                });
            }
        });
    });
    if let Some(id) = remove {
        draft.attachments.retain(|a| a.id != id);
    }
    edit
}

/// The quick "like" button: Zalo's thumbs-up emoji when its sheet is installed, else the
/// Phosphor thumbs-up in the warm yellow of the official client's.
fn like_button(ui: &mut Ui, hint: &str) -> egui::Response {
    if crate::emoji_art::installed(ui.ctx()).is_some() {
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        return crate::emoji_art::button(ui, "\u{1F44D}", 22.0, side).on_hover_text(hint);
    }
    // The system emoji font draws the thumbs-up in colour.
    let paint = |p: &egui::Painter, c, _| {
        p.text(
            c,
            egui::Align2::CENTER_CENTER,
            "\u{1F44D}",
            egui::FontId::proportional(22.0),
            egui::Color32::WHITE,
        );
    };
    IconButton::painted(hint, &paint).show(ui)
}

/// In place of the input when only the owner and admins may send in the group.
fn send_locked(ui: &mut Ui) {
    let p = crate::theme::palette(ui);
    ui.painter().hline(
        ui.available_rect_before_wrap().x_range(),
        ui.available_rect_before_wrap().min.y,
        egui::Stroke::new(1.0, p.divider),
    );
    ui.add_space(18.0);
    ui.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new(t("composer.send_locked"))
                .size(FONT)
                .color(p.text_secondary),
        );
    });
    ui.add_space(18.0);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod prefill_tests {
    use super::*;

    #[test]
    fn a_greeting_fills_only_its_empty_composer_once() {
        let ctx = egui::Context::default();
        let conv = ConvId::new("a");
        request_prefill(&ctx, conv.clone(), "Happy birthday!".into());
        let mut other = Draft::default();
        apply_prefill(&ctx, &ConvId::new("b"), &mut other);
        assert!(other.text.is_empty());
        let mut draft = Draft::default();
        apply_prefill(&ctx, &conv, &mut draft);
        assert_eq!(draft.text, "Happy birthday!");
        let mut again = Draft::default();
        apply_prefill(&ctx, &conv, &mut again);
        assert!(again.text.is_empty());

        request_prefill(&ctx, conv.clone(), "x".into());
        apply_prefill(&ctx, &conv, &mut draft);
        assert_eq!(draft.text, "Happy birthday!", "typed text stays");
    }
}
