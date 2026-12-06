//! The conversation screen: header, [`MessageLog`] and composer.

use crate::i18n::{t, tf};
use egui::Ui;
use zalor_model::{ConvId, Conversation, ConversationKind, MsgId, PinnedMessage, State};

use crate::composer::{Composer, ComposerOutput};
use crate::message_log::{LogAction, MessageLog};
use crate::pin_banner::{PinAction, PinBanner};
use crate::reactions::WhoReacted;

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
    /// The header's back button (single-pane layout): back to the chat list.
    Back,
    /// The user edited the composer (the model throttles the typing call).
    Typing,
    /// The profile dialog, unblock: from the header and the strip under it.
    Contacts(crate::contacts::ContactsAction),
}

/// How the conversation fits the window's layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chrome {
    /// The info panel is shown (the header toggle's state).
    pub info_open: bool,
    /// A back button before the avatar (single-pane layout).
    pub back: bool,
    /// Narrow window: the header leaves out the buttons that do nothing yet.
    pub compact: bool,
}

const HEADER_HEIGHT: f32 = 68.0;
const HEADER_AVATAR: f32 = 48.0;

/// The header (docs/ui-reference.md §2 S3): avatar, name and subtitle, then icon buttons: voice
/// and video call (1-1 chats), add member (groups), search and the info-panel toggle.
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
    if let ConversationKind::Direct { peer } = &c.kind
        && c.special == zalor_model::SpecialChat::None
    {
        let hit = egui::Rect::from_center_size(center, egui::Vec2::splat(avatar));
        let profile = ui
            .interact(
                hit,
                ui.scope_id().with("header-avatar"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("View profile");
        if profile.clicked() {
            actions.push(ConversationAction::Contacts(
                crate::contacts::ContactsAction::Profile(peer.clone()),
            ));
        }
    }
    let direct = matches!(c.kind, ConversationKind::Direct { .. });
    let buttons = match (chrome.compact, direct) {
        (true, false) => 1.0,
        (false, true) => 4.0,
        (true, true) | (false, false) => 3.0,
    } * 40.0;
    let text_left = rect.min.x + avatar + 12.0;
    let text_width = (rect.max.x - buttons - text_left - 8.0).max(40.0);
    let mut name = egui::text::LayoutJob::simple_singleline(
        c.name.clone(),
        crate::theme::semibold(17.0),
        p.text,
    );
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
        (None, ConversationKind::Group { member_count }) => Some(ui.painter().layout_no_wrap(
            format!(
                "{} {}",
                crate::icons::USER,
                tf("conv.members", &[("n", &member_count.to_string())])
            ),
            crate::theme::regular(13.0),
            p.text_secondary,
        )),
        (None, ConversationKind::Direct { .. }) => crate::special_chat::subtitle(c).map(|s| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), crate::theme::regular(13.0), p.text_secondary)
        }),
    };
    let total = name.size().y + subtitle.as_ref().map_or(0.0, |s| s.size().y + 2.0);
    let mut y = rect.center().y - total / 2.0;
    ui.painter().galley(
        egui::pos2(text_left, y),
        name.clone(),
        egui::Color32::PLACEHOLDER,
    );
    y += name.size().y + 2.0;
    if let Some(subtitle) = subtitle {
        crate::presence::paint_text(ui.painter(), egui::pos2(text_left, y), &subtitle);
    }

    actions.extend(header_buttons(ui, state, direct, chrome));
    actions
}

/// The header's icon buttons, right to left: info panel, search, then voice and video call
/// (1-1 chats) or add member (groups). Compact headers keep only the info panel and the calls.
fn header_buttons(
    ui: &mut Ui,
    state: &State,
    direct: bool,
    chrome: Chrome,
) -> Vec<ConversationAction> {
    let info_open = chrome.info_open;
    let mut actions = Vec::new();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        use crate::widgets::icon_button;
        ui.spacing_mut().item_spacing.x = 8.0;
        let hint = if info_open {
            t("conv.hide_info")
        } else {
            t("conv.show_info")
        };
        if icon_button(
            ui,
            crate::icons::SIDEBAR_SIMPLE,
            32.0,
            hint,
            true,
            info_open,
        )
        .clicked()
        {
            actions.push(ConversationAction::ToggleInfoPanel);
        }
        if !chrome.compact {
            icon_button(
                ui,
                crate::icons::MAGNIFYING_GLASS,
                32.0,
                t("conv.search_soon"),
                false,
                false,
            );
        }
        if direct {
            let idle = state.call().is_none();
            let hint = if idle {
                t("conv.voice_call")
            } else {
                t("conv.call_running")
            };
            if icon_button(ui, crate::icons::PHONE, 32.0, hint, idle, false).clicked() {
                actions.push(ConversationAction::Call);
            }
            let hint = if idle {
                t("conv.video_call")
            } else {
                t("conv.call_running")
            };
            if icon_button(ui, crate::icons::VIDEO_CAMERA, 32.0, hint, idle, false).clicked() {
                actions.push(ConversationAction::VideoCall);
            }
        } else if !chrome.compact {
            icon_button(
                ui,
                crate::icons::USER_PLUS,
                32.0,
                t("conv.add_members_soon"),
                false,
                false,
            );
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
}

impl ConversationView {
    /// Shows `text` under the composer (a composer action's notice).
    pub fn composer_notice(&mut self, text: String) {
        self.composer.set_notice(text);
    }

    /// Shows `conv`, fitted to the window's layout by `chrome`.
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

        actions.extend(
            crate::contacts::strip::show(ui, state, c)
                .into_iter()
                .map(ConversationAction::Contacts),
        );

        if PinBanner::has_pins(state, conv) {
            let pin_actions = egui::Panel::top("zalor-pin-banner")
                .frame(egui::Frame::new().fill(crate::theme::palette(ui).surface))
                .show(ui, |ui| self.pins.show(ui, state, conv))
                .inner;
            for action in pin_actions {
                match action {
                    PinAction::Open(msg) => self.open_pin(state, conv, &msg),
                    PinAction::Unpin(msg) => actions.push(ConversationAction::Unpin(msg)),
                }
            }
        }

        egui::Panel::bottom("zalor-composer-panel").show(ui, |ui| {
            crate::presence::typing_bar(ui, state, conv);
            ui.add_space(6.0);
            if crate::presence::composing(ui) {
                actions.push(ConversationAction::Typing);
            }
            actions.extend(
                self.composer
                    .show(ui, state, conv)
                    .into_iter()
                    .map(|out| ConversationAction::Composer(Box::new(out))),
            );
            ui.add_space(6.0);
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
                        .on_hover_text(
                            "Copies your message history from the Zalo app on your phone. \
                             The phone asks you to confirm.",
                        )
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
                for action in self.log.show(ui, state, conv) {
                    match action {
                        LogAction::ShowReactions(uid) => {
                            self.who = Some(WhoReacted::new(conv.clone(), uid));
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
                        other => actions.push(ConversationAction::Log(other)),
                    }
                }
            });
        self.dialogs(ui.ctx(), state, conv);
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

    /// The "who reacted" dialog and the pinned-message preview, for `conv`.
    fn dialogs(&mut self, ctx: &egui::Context, state: &State, conv: &ConvId) {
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
    }
}
