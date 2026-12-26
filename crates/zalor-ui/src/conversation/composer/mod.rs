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
mod editor;
mod format;
mod gifs;
pub mod icons;
mod link_preview;
mod outbox;
mod panel;
mod persist;
pub(crate) mod quick_manager;
mod sheet_paste;
pub(crate) mod shortcuts;
mod show;
mod sticker_suggest;
mod stickers;
use crate::tokens::{pad, text};
pub(crate) use stickers::favorite_on_right_click;
pub mod styled;
mod suggest;
mod toolbar;
mod urgency;
mod writing;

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
pub use outbox::OutboxAction;
pub(crate) use outbox::{connection_said, open_alone, waiting_words};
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
    /// A change to what is kept on this device.
    MyStickers(Box<zalor_model::my_stickers::MyStickersEdit>),
    /// Send one of the person's own stickers, as a picture.
    SendOwn(Box<zalor_model::my_stickers::OwnSticker>),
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
        /// The pictures pasted into the input.
        images: Vec<zalor_model::DraftImage>,
    },
    /// The older draft of `conv` was taken over or discarded.
    DropOlderDraft(ConvId),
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
    /// Own quick messages, own words, planned messages ([`zalor_model::writing`]).
    Writing(zalor_model::writing::WritingOp),
    /// Something done with a message that is not sent yet.
    Outbox(OutboxAction),
}

zalo_redact::redacted_debug!(
    enum ComposerOutput {
        Send,
        DropOlderDraft,
        Sticker,
        Action,
        Request,
        Draft,
        LinkText,
        CloseLink,
        Urgency,
        Voice,
        Outbox,
    },
    nested {
        Gif,
        Dispatch,
        Quick,
        Writing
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
        ComposerOutput::Writing(op) => {
            let commands = core.state_mut().writing_op(op, now);
            core.dispatch_all(commands);
            core.reschedule();
            None
        }
        ComposerOutput::Quick(quick_manager::QuickAction::Save { id, keyword, text }) => {
            core.state_mut().save_quick_message(id, &keyword, &text)
        }
        ComposerOutput::Quick(quick_manager::QuickAction::Delete(id)) => {
            core.state_mut().delete_quick_message(id)
        }
        ComposerOutput::Draft {
            conv,
            draft,
            images,
        } => core.state_mut().save_draft_with(&conv, draft, images, now),
        ComposerOutput::DropOlderDraft(conv) => core.state_mut().drop_older_draft(&conv),
        ComposerOutput::Outbox(OutboxAction::Took) => {
            core.state_mut().taken_back_done(conv);
            None
        }
        ComposerOutput::Outbox(action) => outbox_command(core, action),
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
                    let commands = s.suggest_stickers_for(conv, &text);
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
                Request::MyStickers(edit) => s.edit_my_stickers(*edit),
                Request::SendOwn(own) => {
                    let photo = crate::attach::pick::photo_from_png(
                        "sticker.png",
                        own.png.to_vec(),
                        (own.width, own.height),
                    );
                    s.send_photos(conv, vec![photo], false, now)
                }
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
        preview: crate::system_line::body_line(&m.body),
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
const FONT: f32 = text::SUBTITLE;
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
    /// The chat the notice is about.
    notice_for: Option<ConvId>,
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
    /// The writing tools ([`writing`]).
    writing: writing::Tools,
    /// The quick-message manager ([`quick_manager`]).
    quick_manager: quick_manager::Manager,
    /// The line about unsent messages and their sheet ([`outbox`]).
    outbox: outbox::Panel,
    /// The `@gif` / `@sticker` results ([`command`]).
    command: command::CommandStrip,
    /// Escape left the command in the draft.
    command_dismissed: bool,
    /// The text each conversation's link preview last saw.
    link_seen: HashMap<ConvId, String>,
}

impl Composer {
    /// Lets go of the inputs of other chats that hold nothing: after a message is sent there
    /// is still its undo history. What has text, a quote or a picture stays.
    fn drop_blank_drafts(&mut self) {
        let persist = &self.persist;
        self.drafts
            .retain(|conv, d| !persist.settled_blank(conv, d));
        let drafts = &self.drafts;
        self.link_seen.retain(|conv, _| drafts.contains_key(conv));
    }
}

fn prefill_id() -> egui::Id {
    egui::Id::unique("zalor-composer-prefill")
}

/// Types `text` into `conv`'s composer the next time it is shown, if it is empty. Nothing is sent.
pub fn request_prefill(ctx: &egui::Context, conv: ConvId, text: String) {
    ctx.data_mut(|d| d.insert_temp(prefill_id(), (conv, text)));
    ctx.memory_mut(|m| m.request_focus(input_id()));
}

/// What the user asked of the queue, from a composer or from the sheet without a chat.
fn outbox_command(core: &mut ModelCore, action: OutboxAction) -> Option<Command> {
    match action {
        OutboxAction::Retry(id) => {
            let conv = core.state().outbox_entry(id)?.conv.clone();
            core.state_mut().retry_send(&conv, id)
        }
        OutboxAction::SendWithTime(id, ttl_ms) => core.state().send_with_time(id, ttl_ms),
        OutboxAction::Delete(id) => core.state_mut().delete_queued(id),
        OutboxAction::Edit(id) => core.state().edit_queued(id),
        OutboxAction::SendHeld => core.state().send_held(),
        OutboxAction::Hold => core.state().hold_queued(),
        OutboxAction::Answer(send) => core.state_mut().answer_outbox_question(send),
        // Only a composer takes text in.
        OutboxAction::Took => None,
    }
}

/// The unsent messages while no chat is open ([`open_alone`]).
pub(crate) fn outbox_without_chat(ui: &mut Ui, core: &mut ModelCore) {
    for action in outbox::show_alone(ui, core.state()) {
        let command = outbox_command(core, action);
        core.dispatch_all(command);
    }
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
    /// Saves what is typed for `conv` now, without waiting for the typing to pause.
    pub(crate) fn save_now(&mut self, conv: &ConvId, state: &mut State) -> Option<Command> {
        let mut out = Vec::new();
        self.persist.flush_now(&self.drafts, conv, &mut out);
        match out.pop()? {
            ComposerOutput::Draft {
                conv,
                draft,
                images,
            } => {
                let now = crate::time_fmt::now();
                state.save_draft_with(&conv, draft, images, now)
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn type_text(&mut self, conv: &ConvId, text: &str) {
        let draft = Draft::from_rich(&zalor_model::RichText::plain(text), None);
        self.drafts.insert(conv.clone(), draft);
    }

    /// Whether a pasted picture can go into `conv`'s box now: not where only admins write, nor
    /// under a recording.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn takes_pictures(&self, state: &State, conv: &ConvId) -> bool {
        let locked = state
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group)
            && !state.may(conv, zalor_model::group_admin::Action::SendMessage);
        !locked && !self.voice.is_active(conv)
    }

    /// Puts a picture into `conv`'s box, to wait there for Send.
    pub(crate) fn add_picture(&mut self, conv: &ConvId, image: egui::ColorImage) {
        self.next_image += 1;
        let id = self.next_image;
        self.drafts
            .entry(conv.clone())
            .or_default()
            .attachments
            .push(PastedImage {
                id,
                image: std::sync::Arc::new(image),
            });
    }

    /// The pictures waiting in `conv`'s box.
    #[cfg(test)]
    pub(crate) fn pictures(&self, conv: &ConvId) -> usize {
        self.drafts.get(conv).map_or(0, |d| d.attachments.len())
    }

    pub(crate) fn typed(&self, conv: &ConvId) -> &str {
        self.drafts.get(conv).map_or("", |d| d.text.as_str())
    }

    /// Lets go of `conv`'s input: another window or surface has written in it since.
    pub(crate) fn release(&mut self, conv: &ConvId) {
        self.drafts.remove(conv);
        self.persist.forget(conv);
        self.link_seen.remove(conv);
    }

    /// The chats this box holds input of.
    pub(crate) fn held(&self) -> Vec<ConvId> {
        self.drafts.keys().cloned().collect()
    }

    pub(crate) fn unsaved(&mut self, conv: &ConvId) -> Option<crate::app::composers::Unsaved> {
        self.persist.unsaved(&self.drafts, conv)
    }

    /// Moves `conv`'s unsent input (text, reply, pictures) into `to`, the composer of the
    /// window that shows the conversation from now on.
    pub(crate) fn move_draft(&mut self, to: &mut Self, conv: &ConvId) {
        // Pictures keep their ids, so the other composer numbers its own after them.
        to.next_image = to.next_image.max(self.next_image);
        if let Some(mut draft) = self.drafts.remove(conv) {
            // What was put into the other box meanwhile (a snapshot of a call) stays with it.
            if let Some(there) = to.drafts.remove(conv) {
                draft.attachments.extend(there.attachments);
            }
            to.drafts.insert(conv.clone(), draft);
        }
        self.persist.move_to(&mut to.persist, conv);
    }
}

impl Composer {
    /// Saves the draft still waiting for a pause in typing: the account is about to change.
    pub(crate) fn flush_draft(&mut self, core: &mut ModelCore) {
        let Some(conv) = self.persist.current_conv() else {
            return;
        };
        if let Some(command) = self.save_now(&conv, core.state_mut()) {
            core.dispatch(command);
        }
    }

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

    /// Whether a kept recording is being listened to.
    pub fn preview_playing(&self) -> bool {
        self.voice.preview_playing()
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

/// The side of a pasted picture's preview.
const THUMBNAIL: f32 = 40.0;
/// The most pixels along a side of the preview's texture: enough for a dense screen, and far
/// within what any GPU takes (a pasted screenshot need not be).
const THUMBNAIL_PIXELS: usize = 160;

type Thumbnails = Arc<Vec<((u64, usize), egui::TextureHandle)>>;

/// `image` sampled down to at most [`THUMBNAIL_PIXELS`] a side.
fn shrunk(image: &egui::ColorImage) -> egui::ColorImage {
    let [w, h] = image.size;
    let step = w.max(h).div_ceil(THUMBNAIL_PIXELS).max(1);
    let size = [w.div_ceil(step), h.div_ceil(step)];
    let pixels = (0..h)
        .step_by(step)
        .flat_map(|y| (0..w).step_by(step).map(move |x| image.pixels[y * w + x]))
        .collect();
    egui::ColorImage::new(size, pixels)
}

/// The previews of the pasted pictures `attachments`, made once for each; those of pictures
/// that are gone are freed.
fn thumbnails(ctx: &egui::Context, conv: &ConvId, attachments: &[PastedImage]) -> Thumbnails {
    let id = egui::Id::unique(("zalor-pasted-thumbnails", conv.as_str()));
    let old: Thumbnails = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let keys: Vec<(u64, usize)> = attachments
        .iter()
        .map(|a| (a.id, Arc::as_ptr(&a.image) as usize))
        .collect();
    if keys.iter().eq(old.iter().map(|(k, _)| k)) {
        return old;
    }
    let new: Thumbnails = Arc::new(
        keys.into_iter()
            .zip(attachments)
            .map(|(key, a)| {
                let texture = old.iter().find(|(k, _)| *k == key).map_or_else(
                    || ctx.load_texture("pasted", shrunk(&a.image), egui::TextureOptions::LINEAR),
                    |(_, t)| t.clone(),
                );
                (key, texture)
            })
            .collect(),
    );
    ctx.data_mut(|d| d.insert_temp(id, new.clone()));
    new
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
            .inner_margin(egui::Margin::symmetric(pad::M, pad::XS))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(icons::QUOTES)
                            .color(p.primary)
                            .size(size::ICON),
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
                            crate::theme::regular(text::SMALL),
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
fn attachment_chips(ui: &mut Ui, conv: &ConvId, draft: &mut Draft) -> Option<ComposerAction> {
    if draft.attachments.is_empty() {
        thumbnails(ui.ctx(), conv, &[]);
        return None;
    }
    // What the editor finished since the last pass.
    for a in &mut draft.attachments {
        if let Some(image) = crate::attach::take_edited(ui.ctx(), a.id) {
            a.image = image;
        }
    }
    let pictures = thumbnails(ui.ctx(), conv, &draft.attachments);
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
                    if let Some((_, picture)) = pictures.iter().find(|((id, _), _)| *id == a.id) {
                        let side = egui::vec2(THUMBNAIL, THUMBNAIL);
                        ui.add(egui::Image::new(picture).fit_to_exact_size(side));
                    }
                    let text = ui
                        .add(egui::Label::new(label).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(t("editor.edit"));
                    crate::components::named(&text, || t("editor.edit").to_owned());
                    if text.clicked() {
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
            crate::theme::regular(text::LARGE),
            crate::tokens::overlay::FG,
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
    ui.add_space(space::XL);
    ui.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new(t("composer.send_locked"))
                .size(FONT)
                .color(p.text_secondary),
        );
    });
    ui.add_space(space::XL);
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
