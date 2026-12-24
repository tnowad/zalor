//! The conversation screen: header, [`MessageLog`] and composer.

use crate::i18n::{t, tf};
use egui::Ui;
use zalor_model::{ConvId, Conversation, ConversationKind, MsgId, PinnedMessage, State, UserId};

use crate::composer::{Composer, ComposerOutput};
use crate::forward_dialog::{ForwardDialog, ForwardRequest};
use crate::member_dialog::AddMemberDialog;
use crate::message_log::{LogAction, MessageLog};
use crate::msg_dialogs::{MsgDialog, MsgRequest};
use crate::pin_banner::{PinAction, PinBanner};
use crate::reactions::WhoReacted;
use crate::search_bar::{Move, SearchBar};
use crate::seen_dialog::SeenDialog;
use crate::sticker_pack_dialog::StickerPackDialog;

#[derive(Clone, Debug, PartialEq)]
pub enum ConversationAction {
    /// The composer's output ([`crate::composer::apply`]).
    Composer(Box<ComposerOutput>),
    Log(LogAction),
    /// The user asked to sync the history from the phone (from the empty-chat notice).
    SyncFromPhone,
    /// The call button of a 1-1 chat.
    Call,
    /// The video call button of a 1-1 chat.
    VideoCall,
    /// The header's info-panel button.
    ToggleInfoPanel,
    /// Unpin the pinned message with this server id (from the pin banner).
    Unpin(MsgId),
    /// Move a group's pin above the others.
    PinToTop(MsgId),
    /// The header's back button (single-pane layout): back to the chat list.
    Back,
    /// The user edited the composer (the model throttles the typing call).
    Typing,
    /// The profile dialog, unblock: from the header and the strip under it.
    Contacts(crate::contacts::ContactsAction),
    /// Forward a message to the chosen conversations (the forward dialog's Forward).
    Forward(ForwardRequest),
    /// Delete the message with this row id for this account only.
    DeleteForMe(u64),
    /// Admin deletion of another member's message, confirmed.
    DeleteForAll(u64),
    /// Recall these rows (own messages) for everyone.
    Recall(Vec<u64>),
    /// A message dialog's request (report).
    Message(MsgRequest),
    /// Add people to the group (the add-members dialog's Add).
    AddMembers(Vec<UserId>),
    /// Look these phone numbers up (the "Add members" dialog).
    FindPhones(Vec<String>),
    /// Load the open group's members (the "seen by" dialog lists them).
    LoadMembers,
    /// The header's search button.
    ToggleSearch,
    /// The header's add-member button (groups).
    AddMember,
    /// The answer to "turn end-to-end encryption off?".
    E2eeOffer(bool),
    /// Start a new group (the full encrypted group's dialog).
    NewGroup,
}

/// How the conversation fits the window's layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent layout flags")]
pub struct Chrome {
    /// The info panel is shown (the header toggle's state).
    pub info_open: bool,
    /// A back button before the avatar (single-pane layout).
    pub back: bool,
    /// Narrow window: the header leaves out the buttons that do nothing yet.
    pub compact: bool,
    /// The in-chat search bar is open (the header's search button is lit).
    pub search_open: bool,
}

/// The header's height, with its divider as the last pixel row (the official client's divider
/// is on y=68 of the window, so the 1 px line sits in row 69 of the strip).
pub const HEADER_HEIGHT: f32 = 69.0;
/// The header divider's colour in the light theme (the dark theme keeps its own divider).
const HEADER_DIVIDER_LIGHT: egui::Color32 = egui::Color32::from_rgb(0xc8, 0xc8, 0xcc);
/// The gap between the name and the subtitle under it.
const NAME_GAP: f32 = 4.5;
const HEADER_AVATAR: f32 = 48.0;

/// The header (docs/ui-reference.md §2 S3): avatar, name and subtitle, then icon buttons: voice
/// and video call (1-1 chats), add member (groups), search and the info-panel toggle.
#[expect(
    clippy::too_many_lines,
    reason = "avatar, name, subtitle and buttons of one header"
)]
fn header(ui: &mut Ui, state: &State, c: &Conversation, chrome: Chrome) -> Vec<ConversationAction> {
    let mut actions = Vec::new();
    let p = crate::theme::palette(ui);
    let mut rect = ui.max_rect();
    if chrome.back {
        let button = egui::Rect::from_center_size(
            egui::pos2(rect.min.x + 16.0, rect.center().y),
            egui::Vec2::splat(32.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        if crate::widgets::icon_button(
            &mut child,
            crate::icons::CARET_LEFT,
            32.0,
            t("conv.back"),
            true,
            false,
        )
        .clicked()
        {
            actions.push(ConversationAction::Back);
        }
        rect.min.x += 40.0;
    }
    let avatar = if chrome.compact { 40.0 } else { HEADER_AVATAR };
    let center = egui::pos2(rect.min.x + avatar / 2.0, rect.center().y);
    crate::special_chat::avatar(ui, state, c, center, avatar);
    crate::presence::dot_for(ui, state, c, center, avatar);
    actions.extend(avatar_click(ui, c, center, avatar));
    let direct = matches!(c.kind, ConversationKind::Direct { .. });
    // Info and the two call buttons; wide: search too, and "add members" in a group.
    let calls = has_calls(c);
    let buttons = (1.0
        + if chrome.compact { 0.0 } else { 1.0 }
        + if calls { 2.0 } else { 0.0 }
        + if direct || chrome.compact { 0.0 } else { 1.0 })
        * 40.0;
    let text_left = rect.min.x + avatar + 12.0;
    // Room for the end-to-end encryption lock after the name.
    let lock_room = if state.e2ee(&c.id).is_some() {
        24.0
    } else {
        0.0
    };
    let text_width = (rect.max.x - buttons - text_left - 8.0 - lock_room).max(40.0);
    let mut name = crate::emoji_art::single_line(&c.name, crate::theme::semibold(17.0), p.text);
    name.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
    let name = ui.painter().layout_job(name);
    let live = crate::presence::header_line(state, c, crate::time_fmt::now());
    let subtitle = match (&live, &c.kind) {
        // A group's typing line names people, maybe with emoji.
        (Some((text, typing)), _) => Some(ui.painter().layout_job(crate::presence::text_job(
            text,
            &egui::TextFormat::simple(
                crate::theme::regular(13.0),
                if *typing { p.primary } else { p.text_secondary },
            ),
        ))),
        (None, ConversationKind::Group { member_count }) => {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                crate::icons::USER,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(16.0),
                    color: p.text,
                    valign: egui::Align::Center,
                    ..egui::TextFormat::default()
                },
            );
            job.append(
                &format!(
                    " {}",
                    tf("conv.members", &[("n", &member_count.to_string())])
                ),
                0.0,
                egui::TextFormat {
                    font_id: crate::theme::regular(14.0),
                    color: p.text,
                    valign: egui::Align::Center,
                    ..egui::TextFormat::default()
                },
            );
            Some(ui.painter().layout_job(job))
        }
        (None, ConversationKind::Direct { .. }) => crate::special_chat::subtitle(c).map(|s| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), crate::theme::regular(13.0), p.text_secondary)
        }),
    };
    let total = name.size().y + subtitle.as_ref().map_or(0.0, |s| s.size().y + NAME_GAP);
    let mut y = rect.center().y - total / 2.0 + 2.25;
    crate::emoji_art::paint_galley(ui.painter(), egui::pos2(text_left, y), &name, p.text);
    crate::e2ee::header_lock(
        ui,
        state,
        &c.id,
        text_left + name.size().x,
        y + name.size().y / 2.0,
    );
    y += name.size().y + NAME_GAP;
    if let Some(subtitle) = subtitle {
        crate::presence::paint_text(ui.painter(), egui::pos2(text_left, y), &subtitle);
        // A group's subtitle ends with a divider and the label (tag) icon.
        if live.is_none() && matches!(c.kind, ConversationKind::Group { .. }) {
            let x = text_left + subtitle.size().x + 9.0;
            let mid = y + subtitle.size().y / 2.0;
            ui.painter()
                .vline(x, mid - 7.0..=mid + 7.0, (1.0, p.divider));
            crate::widgets::thin_glyph(
                ui.painter(),
                egui::pos2(x + 15.0, mid),
                crate::icons::TAG_SIMPLE,
                17.0,
                p.text_secondary,
            );
        }
    }

    let restricted = state.community_restricted(&c.id);
    actions.extend(header_buttons(ui, state, direct, calls, restricted, chrome));
    actions
}

/// The header avatar of a 1-1 chat with a person: a click opens their profile.
fn avatar_click(
    ui: &Ui,
    c: &Conversation,
    center: egui::Pos2,
    size: f32,
) -> Option<ConversationAction> {
    let ConversationKind::Direct { peer } = &c.kind else {
        return None;
    };
    if c.special == zalor_model::SpecialChat::MyCloud {
        return None;
    }
    let hit = egui::Rect::from_center_size(center, egui::Vec2::splat(size));
    ui.interact(
        hit,
        ui.scope_id().with("header-avatar"),
        egui::Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(t("chat.view_profile"))
    .clicked()
    .then(|| ConversationAction::Contacts(crate::contacts::ContactsAction::Profile(peer.clone())))
}

/// Whether the header offers voice and video calls: in 1-1 chats and groups (a group call goes
/// to the whole group), not in the "send to me" cloud chat.
fn has_calls(c: &Conversation) -> bool {
    c.special != zalor_model::SpecialChat::MyCloud
}

/// The header's icon buttons, right to left: info panel, search, then add member (groups) and
/// the voice and video call (1-1 chats, not the cloud chat). Compact headers keep only the info
/// panel and the calls. The official client's header has thin, 20 px icons.
fn header_buttons(
    ui: &mut Ui,
    state: &State,
    direct: bool,
    calls: bool,
    restricted: bool,
    chrome: Chrome,
) -> Vec<ConversationAction> {
    use crate::widgets::{paint_panel_toggle, paint_users_plus, thin_glyph, thin_icon_button};
    let info_open = chrome.info_open;
    let mut actions = Vec::new();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let hint = if info_open {
            t("conv.hide_info")
        } else {
            t("conv.show_info")
        };
        if thin_icon_button(ui, 32.0, hint, info_open, &|p, c, color| {
            paint_panel_toggle(p, c, color);
        })
        .clicked()
        {
            actions.push(ConversationAction::ToggleInfoPanel);
        }
        if !chrome.compact
            && thin_icon_button(
                ui,
                32.0,
                t("chat.search_hint"),
                chrome.search_open,
                &|p, c, color| thin_glyph(p, c, crate::icons::MAGNIFYING_GLASS, 20.0, color),
            )
            .clicked()
        {
            actions.push(ConversationAction::ToggleSearch);
        }
        if !direct
            && !chrome.compact
            && thin_icon_button(ui, 32.0, t("info.add_members"), false, &|p, c, color| {
                paint_users_plus(p, c, 20.0, color);
            })
            .clicked()
        {
            actions.push(ConversationAction::AddMember);
        }
        // A group call goes to the whole group (`docs/re/calls.md` §10).
        if calls {
            use crate::widgets::icon_button;
            let idle = state.call().is_none() && !restricted;
            let hint = match (idle, direct) {
                (false, _) if restricted => t("conv.call_admins_only"),
                (false, _) => t("conv.call_running"),
                (true, true) => t("conv.voice_call"),
                (true, false) => t("group_call.voice_call"),
            };
            if icon_button(ui, crate::icons::PHONE, 32.0, hint, idle, false).clicked() {
                actions.push(ConversationAction::Call);
            }
            let hint = match (idle, direct) {
                (false, _) if restricted => t("conv.call_admins_only"),
                (false, _) => t("conv.call_running"),
                (true, true) => t("conv.video_call"),
                (true, false) => t("group_call.video_call"),
            };
            if icon_button(ui, crate::icons::VIDEO_CAMERA, 32.0, hint, idle, false).clicked() {
                actions.push(ConversationAction::VideoCall);
            }
        }
    });
    actions
}

#[derive(Default)]
pub struct ConversationView {
    log: MessageLog,
    composer: Composer,
    pins: PinBanner,
    /// The open "who reacted" dialog.
    who: Option<WhoReacted>,
    /// A pinned message that is not loaded, shown from the pin's own copy.
    pin_preview: Option<(ConvId, PinnedMessage)>,
    /// The in-chat search bar.
    search: SearchBar,
    forward: Option<ForwardDialog>,
    add_members: Option<AddMemberDialog>,
    seen: Option<SeenDialog>,
    /// "Message detail" or the report of a message.
    msg_dialog: Option<MsgDialog>,
    /// The sticker pack of a clicked sticker.
    sticker_pack: Option<StickerPackDialog>,
    sticker_store: Option<crate::sticker_store_dialog::StickerStoreDialog>,
    /// The selection mode's Recall / Delete confirmation.
    confirm: Option<crate::multi_actions::Confirm>,
}

impl ConversationView {
    /// Shows `text` under the composer (a composer action's notice).
    pub fn composer_notice(&mut self, text: String) {
        self.composer.set_notice(text);
    }

    /// Shows `conv`, fitted to the window's layout by `chrome`.
    #[expect(
        clippy::too_many_lines,
        reason = "the panels of the conversation screen"
    )]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        chrome: Chrome,
    ) -> Vec<ConversationAction> {
        let mut actions = Vec::new();
        let Some(c) = state.conversation(conv) else {
            return actions;
        };
        let chrome = Chrome {
            search_open: self.search.is_open(),
            ..chrome
        };

        // The divider under the header is a shade darker than the other dividers.
        let divider = ui.visuals().widgets.noninteractive.bg_stroke;
        if !ui.visuals().dark_mode {
            ui.visuals_mut().widgets.noninteractive.bg_stroke.color = HEADER_DIVIDER_LIGHT;
        }
        egui::Panel::top("zalor-conv-header")
            .exact_size(HEADER_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(crate::theme::palette(ui).surface)
                    .inner_margin(egui::Margin::symmetric(
                        if chrome.compact { 8 } else { 16 },
                        0,
                    )),
            )
            .show(ui, |ui| actions.extend(header(ui, state, c, chrome)));
        ui.visuals_mut().widgets.noninteractive.bg_stroke = divider;

        actions.extend(
            crate::contacts::strip::show(ui, state, c)
                .into_iter()
                .map(ConversationAction::Contacts),
        );
        let mut search_moves = Vec::new();
        if self.search.is_open() {
            search_moves = egui::Panel::top("zalor-search-bar")
                .frame(
                    egui::Frame::new()
                        .fill(crate::theme::palette(ui).surface)
                        .inner_margin(egui::Margin::symmetric(0, 6)),
                )
                .show(ui, |ui| self.search.show(ui, state, conv))
                .inner;
        } else {
            self.search.show(ui, state, conv);
        }
        for step in search_moves {
            match step {
                Move::Jump(uid) => self.log.jump_to(uid),
                Move::LoadOlder => actions.push(ConversationAction::Log(LogAction::LoadOlder)),
            }
        }
        self.log.set_highlight(self.search.highlight());
        crate::e2ee::notice(ui, state, conv);

        if PinBanner::has_pins(state, conv) {
            // A white card on the page background: 6 px at the sides, 5 px above and below.
            let pin_actions = egui::Panel::top("zalor-pin-banner")
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(crate::theme::palette(ui).page_bg)
                        .inner_margin(egui::Margin::symmetric(6, 5)),
                )
                .show(ui, |ui| self.pins.show(ui, state, conv))
                .inner;
            for action in pin_actions {
                match action {
                    PinAction::Open(msg) => self.open_pin(state, conv, &msg),
                    PinAction::Unpin(msg) => actions.push(ConversationAction::Unpin(msg)),
                    PinAction::ToTop(msg) => actions.push(ConversationAction::PinToTop(msg)),
                }
            }
        }

        // The composer is flush with the panel's edges: its 1 px divider, the 40 px toolbar, its own
        // divider and the 50 px input row (the official client's 92 px).
        egui::Panel::bottom("zalor-composer-panel")
            .frame(
                egui::Frame::new()
                    .fill(crate::theme::palette(ui).surface)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                crate::presence::typing_bar(ui, state, conv);
                crate::card_actions::quick_reply_bar(ui, state, conv);
                if crate::presence::composing(ui) {
                    actions.push(ConversationAction::Typing);
                }
                actions.extend(
                    self.composer
                        .show(ui, state, conv)
                        .into_iter()
                        .map(|out| ConversationAction::Composer(Box::new(out))),
                );
            });

        // Earlier messages are missing (1-1 chats, hidden group history): point at the sync.
        let missing = state.messages(conv).is_some_and(|w| w.notice().is_some());
        if missing {
            let running = state
                .sync_status()
                .is_some_and(zalor_model::SyncStatus::is_active);
            egui::Panel::top("zalor-sync-notice").show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.weak(t("conv.earlier_on_phone"));
                    if running {
                        ui.spinner();
                        ui.weak(t("conv.syncing"));
                    } else if ui
                        .link(t("conv.sync_phone"))
                        .on_hover_text(t("chat.sync_phone_tip"))
                        .clicked()
                    {
                        actions.push(ConversationAction::SyncFromPhone);
                    }
                });
                ui.add_space(4.0);
            });
        }

        let log_frame = egui::Frame::new()
            .fill(crate::theme::palette(ui).chat_bg)
            .inner_margin(egui::Margin::ZERO);
        egui::CentralPanel::default()
            .frame(log_frame)
            .show(ui, |ui| {
                crate::chat_bg::paint(ui, state, conv);
                for action in self.log.show(ui, state, conv) {
                    match action {
                        LogAction::ShowReactions(uid) => {
                            self.who = Some(WhoReacted::new(conv.clone(), uid));
                        }
                        LogAction::Forward(uid) => {
                            self.forward = Some(ForwardDialog::new(conv.clone(), uid));
                        }
                        LogAction::DeleteForAll(uid) => {
                            self.confirm = Some(crate::multi_actions::Confirm::DeleteForAll(uid));
                        }
                        LogAction::LoadMembers => actions.push(ConversationAction::LoadMembers),
                        LogAction::DeleteForMe(uid) => {
                            actions.push(ConversationAction::DeleteForMe(uid));
                        }
                        LogAction::ShowStickerPack(pack) => {
                            self.sticker_pack = Some(StickerPackDialog::new(pack));
                        }
                        LogAction::Recall(uids) => {
                            actions.push(ConversationAction::Recall(uids));
                        }
                        LogAction::RecallSelected(uids) => {
                            self.confirm = Some(crate::multi_actions::Confirm::Recall(uids));
                        }
                        LogAction::DeleteSelected(uids) => {
                            self.confirm = Some(crate::multi_actions::Confirm::DeleteForMe(uids));
                        }
                        LogAction::ForwardSelected(uids) => {
                            self.forward = ForwardDialog::many(conv.clone(), uids);
                        }
                        LogAction::Details(uid) => {
                            self.msg_dialog = Some(MsgDialog::details(conv.clone(), uid));
                            actions.push(ConversationAction::LoadMembers);
                        }
                        LogAction::Report(uid) => {
                            self.msg_dialog = Some(MsgDialog::report(conv.clone(), uid));
                        }
                        LogAction::ShowSeen(uid) => {
                            self.seen = Some(SeenDialog::new(conv.clone(), uid));
                            actions.push(ConversationAction::LoadMembers);
                        }
                        LogAction::Reply(uid) => {
                            if let Some(q) = state
                                .messages(conv)
                                .and_then(|w| w.by_uid(uid))
                                .and_then(crate::composer::quote_of)
                            {
                                self.composer.set_quote(ui.ctx(), conv, q);
                            }
                        }
                        LogAction::ReplyToSelection { uid, selected, at } => {
                            let quote =
                                state
                                    .messages(conv)
                                    .and_then(|w| w.by_uid(uid))
                                    .and_then(|m| {
                                        crate::msg_menu::partial_quote_of(
                                            state, conv, m, &selected, at,
                                        )
                                    });
                            match quote {
                                Some(Ok(q)) => self.composer.set_quote(ui.ctx(), conv, q),
                                Some(Err(_)) => self
                                    .composer
                                    .set_notice(t("msg.quote_too_large").to_owned()),
                                None => {}
                            }
                        }
                        other => actions.push(ConversationAction::Log(other)),
                    }
                }
            });
        actions.extend(self.dialogs(ui.ctx(), state, conv));
        actions
    }

    /// Scrolls to the message with server id `msg` of `conv` and highlights it, once it is
    /// loaded. Returns whether it was (a search result's jump: the app asks again each frame
    /// until the history has loaded).
    pub fn jump_to_message(&mut self, state: &State, conv: &ConvId, msg: &MsgId) -> bool {
        let Some(m) = state.messages(conv).and_then(|w| w.by_server_id(msg)) else {
            return false;
        };
        self.log.jump_to(m.uid);
        true
    }

    /// Opens the add-members dialog for `conv`.
    pub fn open_add_members(&mut self, conv: &ConvId) {
        self.add_members = Some(AddMemberDialog::new(conv.clone()));
    }

    /// Opens the forward dialog for the message with row id `uid` of `conv` (the image viewer's
    /// forward button).
    pub fn open_forward(&mut self, conv: ConvId, uid: u64) {
        self.forward = Some(ForwardDialog::new(conv, uid));
    }

    /// Opens or closes the in-chat search bar.
    pub fn toggle_search(&mut self) {
        self.search.toggle();
    }

    /// Goes to a pinned message: scrolls to it when it is loaded, else shows the pin's copy.
    fn open_pin(&mut self, state: &State, conv: &ConvId, msg: &MsgId) {
        if let Some(m) = state.messages(conv).and_then(|w| w.by_server_id(msg)) {
            self.log.jump_to(m.uid);
        } else if let Some(pin) = state
            .pins(conv)
            .and_then(|b| b.items().iter().find(|p| &p.msg == msg))
        {
            self.pin_preview = Some((conv.clone(), pin.clone()));
        }
    }

    /// The sticker store and the pack dialog.
    fn sticker_dialogs(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        actions: &mut Vec<ConversationAction>,
    ) {
        if crate::sticker_store_dialog::take_open(ctx) {
            self.sticker_store = Some(crate::sticker_store_dialog::StickerStoreDialog::default());
        }
        if let Some(dialog) = &mut self.sticker_store {
            let shown = dialog.show(ctx, state);
            actions.extend(shown.requests.into_iter().map(|r| {
                ConversationAction::Composer(Box::new(crate::composer::ComposerOutput::Request(r)))
            }));
            if let Some(pack) = shown.open_pack {
                self.sticker_pack = Some(StickerPackDialog::new(pack));
            }
            if shown.closed {
                self.sticker_store = None;
            }
        }
        if let Some(dialog) = &self.sticker_pack {
            let shown = dialog.show(ctx, state);
            actions.extend(shown.requests.into_iter().map(|r| {
                ConversationAction::Composer(Box::new(crate::composer::ComposerOutput::Request(r)))
            }));
            if let Some(sticker) = shown.send {
                actions.push(ConversationAction::Composer(Box::new(
                    crate::composer::ComposerOutput::Sticker(
                        sticker,
                        zalor_model::StickerSource::Panel,
                    ),
                )));
            }
            if shown.closed {
                self.sticker_pack = None;
            }
        }
    }

    /// The "who reacted" dialog and the pinned-message preview, for `conv`. Returns what the
    /// forward, add-members and "seen by" dialogs ask for.
    fn dialogs(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        conv: &ConvId,
    ) -> Vec<ConversationAction> {
        let mut actions = Vec::new();
        crate::e2ee::dialogs(ctx, state, conv, &mut self.add_members, &mut actions);
        if let Some(dialog) = &mut self.forward {
            if dialog.is_for(conv) {
                let (request, closed) = dialog.show(ctx, state);
                if let Some(request) = request {
                    // The original leaves the selection mode once the forward is done.
                    crate::msg_select::cancel(ctx);
                    actions.push(ConversationAction::Forward(request));
                }
                if closed {
                    self.forward = None;
                }
            } else {
                self.forward = None;
            }
        }
        if let Some(dialog) = &mut self.add_members {
            if dialog.is_for(conv) {
                let (users, closed) = dialog.show(ctx, state);
                if let Some(phones) = dialog.take_lookup() {
                    actions.push(ConversationAction::FindPhones(phones));
                }
                if let Some(users) = users {
                    actions.push(ConversationAction::AddMembers(users));
                }
                if closed {
                    self.add_members = None;
                }
            } else {
                self.add_members = None;
            }
        }
        if let Some(dialog) = &mut self.seen
            && (!dialog.is_for(conv) || dialog.show(ctx, state))
        {
            self.seen = None;
        }
        if let Some(dialog) = &mut self.msg_dialog {
            let (request, done) = dialog.show(ctx, state, conv);
            actions.extend(request.map(ConversationAction::Message));
            if done {
                self.msg_dialog = None;
            }
        }
        self.sticker_dialogs(ctx, state, &mut actions);
        if let Some(confirm) = self.confirm.take() {
            match confirm.show(ctx) {
                None => self.confirm = Some(confirm),
                Some(crate::multi_actions::Answer::No) => {}
                Some(crate::multi_actions::Answer::Yes(yes)) => {
                    crate::msg_select::cancel(ctx);
                    match yes {
                        crate::multi_actions::Confirm::Recall(uids) => {
                            actions.push(ConversationAction::Recall(uids));
                        }
                        crate::multi_actions::Confirm::DeleteForAll(uid) => {
                            actions.push(ConversationAction::DeleteForAll(uid));
                        }
                        crate::multi_actions::Confirm::DeleteForMe(uids) => {
                            actions.extend(uids.into_iter().map(ConversationAction::DeleteForMe));
                        }
                    }
                }
            }
        }
        if let Some(who) = &mut self.who
            && (&who.conv != conv || who.show(ctx, state))
        {
            self.who = None;
        }
        if let Some((pin_conv, pin)) = &self.pin_preview
            && (pin_conv != conv || crate::pin_banner::show_preview(ctx, state, pin))
        {
            self.pin_preview = None;
        }
        actions
    }
}
