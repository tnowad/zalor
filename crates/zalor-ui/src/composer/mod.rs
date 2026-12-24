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

use crate::model::ModelCore;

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
/// The toolbar's height (its divider below it is one more pixel row).
const TOOLBAR_HEIGHT: f32 = 40.0;
/// The input row's height with one line; it grows to [`MAX_LINES`] lines when typing more.
const INPUT_HEIGHT: f32 = 50.0;
/// Padding above the input's text: with a 15 px font it puts the first baseline about 27 px into
/// the row.
const INPUT_PAD_TOP: i8 = 17;
/// Padding below the input's text.
const INPUT_PAD_BOTTOM: i8 = 7;
/// Lines the input shows before it scrolls.
const MAX_LINES: f32 = 6.0;

fn voice_request_id() -> egui::Id {
    egui::Id::unique("zalor-voice-request")
}

/// Starts recording a voice message for `conv` when its composer is next drawn.
pub(crate) fn request_voice(ctx: &egui::Context, conv: ConvId) {
    ctx.data_mut(|d| d.insert_temp(voice_request_id(), conv));
}

#[derive(Default)]
pub struct Composer {
    drafts: HashMap<ConvId, Draft>,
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

    /// Draws the composer for `conv`.
    #[allow(clippy::too_many_lines)] // one pass: keys, chips, toolbar, input, popup, send
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<ComposerOutput> {
        let mut out = Vec::new();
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
        // A recording belongs to the conversation it started in.
        if self.voice.is_recording() && !self.voice.is_active(conv) {
            self.voice.cancel();
        }
        if self.voice.is_active(conv) {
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
        toolbar(
            ui,
            state,
            conv,
            group,
            &mut self.format,
            &mut self.stickers,
            &mut self.emoji,
            &mut emoji,
            &mut actions,
            &mut sticker,
            &mut out,
            &mut quick_pick,
            &mut manage_quick,
            &mut record,
        );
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
            self.notice = match self.voice.start(conv) {
                Ok(()) => None,
                Err(e) => Some(crate::voice_rec::error_text(&e)),
            };
        }
        if let Some(text) = quick_pick {
            let at = sel.clone();
            new_caret = Some(draft.replace(at, &text));
        }
        if self.format && format::bar(ui, draft, &sel) {
            ctx.memory_mut(|m| m.request_focus(id));
        }

        // The input row.
        let suggesting = trig.is_some() || cmd.is_some();
        let old = draft.text.clone();
        let mut like = false;
        let mut input_rect = ui.available_rect_before_wrap();
        ui.horizontal(|ui| {
            // Right of the input: the emoji and the like (or send) button, 36 px apart and 13 px
            // from the edge.
            let buttons = 2.0 * 32.0 + 4.0 + 13.0 + 8.0;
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
                .max_height(MAX_LINES * row_height + f32::from(INPUT_PAD_TOP + INPUT_PAD_BOTTOM))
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
            let strip = egui::Rect::from_min_max(
                egui::pos2(ui.max_rect().right() - buttons, row.min.y),
                egui::pos2(
                    ui.max_rect().right() - 13.0,
                    row.max.y - (INPUT_HEIGHT - 32.0) / 2.0,
                ),
            );
            let mut strip_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(strip)
                    .layout(egui::Layout::right_to_left(egui::Align::Max)),
            );
            let ui = &mut strip_ui;
            ui.spacing_mut().item_spacing.x = 4.0;
            let empty = draft.is_empty();
            let liked = if empty {
                like_button(ui, t("composer.like"))
            } else {
                crate::widgets::icon_button_colored(
                    ui,
                    crate::icons::PAPER_PLANE_RIGHT,
                    32.0,
                    t("composer.send_tip"),
                    true,
                    false,
                    Some(p.primary),
                )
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
            let button = crate::widgets::thin_icon_button(
                ui,
                32.0,
                t("composer.emoji"),
                false,
                &|p, c, color| crate::widgets::thin_glyph(p, c, crate::icons::SMILEY, 25.0, color),
            );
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

        if let Some(text) = self.notice.clone() {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(text).small().color(p.text_secondary));
                if ui.small_button(crate::icons::X).clicked() {
                    self.notice = None;
                }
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
            .corner_radius(6.0)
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
                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                            (ui.available_width() - 40.0).max(60.0),
                        );
                        ui.label(job);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::widgets::icon_button(
                            ui,
                            crate::icons::X,
                            24.0,
                            t("composer.cancel_reply"),
                            true,
                            false,
                        )
                        .clicked()
                        {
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
                    if ui
                        .small_button(crate::icons::X)
                        .on_hover_text(t("common.remove"))
                        .clicked()
                    {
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

/// The toolbar row and the divider under it.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn toolbar(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    group: bool,
    format_open: &mut bool,
    stickers: &mut stickers::StickerPanel,
    picker: &mut crate::emoji_picker::Picker,
    emoji: &mut Option<String>,
    actions: &mut Vec<ComposerAction>,
    sticker: &mut Option<StickerInfo>,
    out: &mut Vec<ComposerOutput>,
    quick_pick: &mut Option<String>,
    manage_quick: &mut bool,
    record: &mut bool,
) {
    const B: f32 = 32.0;
    // The official toolbar draws thin 20 px icons.
    let thin = |ui: &mut Ui, icon: &str, hint: &str, active: bool| {
        crate::widgets::thin_icon_button(ui, B, hint, active, &|p, c, color| {
            crate::widgets::thin_glyph(p, c, icon, 23.0, color);
        })
    };
    let p = crate::theme::palette(ui);
    let width = ui.available_width();
    // 40 px tall, the icons 44 px apart (the official client's pitch), 8 px in from the edge.
    ui.allocate_ui_with_layout(
        egui::vec2(width, TOOLBAR_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, TOOLBAR_HEIGHT));
            // Closer together when a narrow window cannot hold all ten at that pitch.
            let gap = ((width - 16.0 - 10.0 * B) / 9.0).clamp(0.0, 44.0 - B);
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_space((8.0 - gap / 2.0).max(0.0));
            let button = thin(ui, crate::icons::STICKER, t("composer.stickers"), false);
            if button.clicked() {
                picker.tab = crate::emoji_picker::Tab::Sticker;
            }
            // A birthday card's "Send a greeting" asks for the sticker panel.
            if crate::template_card::take_greet(ui.ctx()) {
                picker.tab = crate::emoji_picker::Tab::Sticker;
                egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
            }
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .align(egui::RectAlign::TOP_START)
                .show(|ui| {
                    let chosen = panel::show(ui, picker, stickers, state);
                    out.extend(chosen.requests.into_iter().map(ComposerOutput::Request));
                    if chosen.sticker.is_some() {
                        *sticker = chosen.sticker;
                        ui.close();
                    }
                    if let Some(g) = chosen.gif {
                        out.push(ComposerOutput::Gif(g));
                        ui.close();
                    }
                    if chosen.emoji.is_some() {
                        *emoji = chosen.emoji;
                    }
                });
            if thin(ui, crate::icons::IMAGE, t("attach.send_photos"), false).clicked() {
                actions.push(ComposerAction::PickPhotos);
            }
            hd_button(ui, B, actions);
            if thin(
                ui,
                crate::icons::PAPERCLIP,
                t("composer.attach_file"),
                false,
            )
            .clicked()
            {
                actions.push(ComposerAction::AttachFile);
            }
            if thin(
                ui,
                crate::icons::IDENTIFICATION_CARD,
                t("composer.name_card"),
                false,
            )
            .clicked()
            {
                actions.push(ComposerAction::ShareContact);
            }
            let shot = thin(ui, crate::icons::SELECTION, t("composer.screenshot"), false);
            if shot.clicked() {
                actions.push(ComposerAction::Screenshot { hide_window: false });
            }
            shot.context_menu(|ui| {
                if ui.button(t("composer.screenshot_hidden")).clicked() {
                    actions.push(ComposerAction::Screenshot { hide_window: true });
                    ui.close();
                }
                for secs in [3u8, 5] {
                    let label = tf("composer.screenshot_delay", &[("s", &secs.to_string())]);
                    if ui.button(label).clicked() {
                        actions.push(ComposerAction::ScreenshotDelayed { secs });
                        ui.close();
                    }
                }
            });
            if thin(ui, crate::icons::MICROPHONE, t("voice_rec.tip"), false).clicked() {
                *record = true;
            }
            if thin(
                ui,
                crate::icons::TEXT_AA,
                t("composer.format_text"),
                *format_open,
            )
            .clicked()
            {
                *format_open = !*format_open;
            }
            let quick = thin(
                ui,
                crate::icons::LIGHTNING,
                t("composer.quick_messages"),
                false,
            );
            if quick.clicked() {
                out.push(ComposerOutput::Request(Request::QuickMessages));
            }
            egui::Popup::menu(&quick)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .align(egui::RectAlign::TOP_START)
                .show(|ui| {
                    ui.set_width(280.0);
                    ui.label(egui::RichText::new(t("composer.quick_messages")).strong());
                    ui.label(
                        egui::RichText::new(t("composer.quick_hint"))
                            .small()
                            .color(p.text_secondary),
                    );
                    if ui.button(t("composer.quick_manage")).clicked() {
                        *manage_quick = true;
                        ui.close();
                    }
                    ui.separator();
                    match state.composer().quick_messages() {
                        None => {
                            ui.spinner();
                        }
                        Some([]) => {
                            ui.weak(t("composer.no_quick"));
                        }
                        Some(list) => {
                            egui::ScrollArea::vertical()
                                .max_height(260.0)
                                .show(ui, |ui| {
                                    for m in list {
                                        let first = m.text.lines().next().unwrap_or_default();
                                        if ui
                                            .add(
                                                egui::Button::new(format!(
                                                    "/{}  {first}",
                                                    m.keyword
                                                ))
                                                .frame_when_inactive(false)
                                                .truncate(),
                                            )
                                            .on_hover_text(&m.text)
                                            .clicked()
                                        {
                                            *quick_pick = Some(m.text.clone());
                                            ui.close();
                                        }
                                    }
                                });
                        }
                    }
                });
            if thin(ui, icons::BANK, t("attach.send_bank"), false).clicked() {
                actions.push(ComposerAction::BankAccount);
            }
            let more = thin(ui, crate::icons::DOTS_THREE, t("common.more"), false);
            egui::Popup::menu(&more)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                .align(egui::RectAlign::TOP_START)
                .show(|ui| {
                    // What the group's settings reserve to admins is greyed out, with the reason.
                    let entry = |ui: &mut Ui, icon: &str, label: &str, allowed: bool| {
                        ui.add_enabled(allowed, egui::Button::new(format!("{icon}  {label}")))
                            .on_disabled_hover_text(t("gadmin.err_permission"))
                            .clicked()
                    };
                    let may_poll = state.may(conv, Action::CreatePoll);
                    let may_post = state.may(conv, Action::CreateNote);
                    if group && entry(ui, icons::CHART_BAR, t("tools.create_poll"), may_poll) {
                        actions.push(ComposerAction::CreatePoll);
                    }
                    if entry(ui, icons::ALARM, t("tools.create_reminder"), may_post) {
                        actions.push(ComposerAction::CreateReminder);
                    }
                    if group && entry(ui, icons::NOTE_PENCIL, t("tools.create_note"), may_post) {
                        actions.push(ComposerAction::CreateNote);
                    }
                    if ui
                        .button(format!(
                            "{}  {}",
                            crate::icons::FOLDER,
                            t("attach.send_folder")
                        ))
                        .clicked()
                    {
                        actions.push(ComposerAction::SendFolder);
                    }
                    if ui
                        .button(format!(
                            "{}  {}",
                            crate::icons::FILE,
                            t("docs.picker_title")
                        ))
                        .clicked()
                    {
                        actions.push(ComposerAction::MyDocuments);
                    }
                    if ui
                        .button(format!(
                            "{}  {}",
                            crate::icons::IMAGE,
                            t("editor.edit_and_send")
                        ))
                        .clicked()
                    {
                        actions.push(ComposerAction::EditPhotos);
                    }
                    if ui
                        .button(format!("{}  {}", icons::NOTE_PENCIL, t("editor.doodle")))
                        .clicked()
                    {
                        actions.push(ComposerAction::Doodle);
                    }
                    urgency::menu(ui, state, conv, out);
                });
        },
    );
    let rule = ui.available_rect_before_wrap();
    ui.painter().hline(
        rule.x_range(),
        rule.min.y + 0.5,
        egui::Stroke::new(1.0, p.divider),
    );
    ui.add_space(1.0);
}

/// The HD / Standard switch for photos, lit while HD is on.
fn hd_button(ui: &mut Ui, size: f32, actions: &mut Vec<ComposerAction>) {
    let on = crate::attach::hd_shown(ui.ctx());
    let hint = if on {
        t("composer.hd_on")
    } else {
        t("composer.hd_off")
    };
    let button = crate::widgets::thin_icon_button(ui, size, hint, on, &|p, c, color| {
        p.text(
            c,
            egui::Align2::CENTER_CENTER,
            "HD",
            crate::theme::semibold(13.0),
            color,
        );
    });
    if button.clicked() {
        actions.push(ComposerAction::ToggleHdPhotos);
    }
}

/// The quick "like" button: Zalo's thumbs-up emoji when its sheet is installed, else the
/// Phosphor thumbs-up in the warm yellow of the official client's.
fn like_button(ui: &mut Ui, hint: &str) -> egui::Response {
    if crate::emoji_art::installed(ui.ctx()).is_some() {
        return crate::emoji_art::button(ui, "\u{1F44D}", 22.0, 32.0).on_hover_text(hint);
    }
    // The system emoji font draws the thumbs-up in colour.
    crate::widgets::thin_icon_button(ui, 32.0, hint, false, &|p, c, _| {
        p.text(
            c,
            egui::Align2::CENTER_CENTER,
            "\u{1F44D}",
            egui::FontId::proportional(22.0),
            egui::Color32::WHITE,
        );
    })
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
