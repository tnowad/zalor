//! The conversation screen: header, [`MessageLog`] and composer.

use std::collections::HashMap;

use egui::text_edit::TextEditState;
use egui::{Id, Key, TextEdit, Ui};
use zalor_model::{ConvId, Conversation, ConversationKind, MsgId, PinnedMessage, State};

use crate::message_log::{LogAction, MessageLog};
use crate::pin_banner::{PinAction, PinBanner};
use crate::reactions::WhoReacted;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationAction {
    Send(String),
    Log(LogAction),
    /// The user asked to sync the history from the phone (from the empty-chat notice).
    SyncFromPhone,
    /// The call button of a 1-1 chat.
    Call,
    /// The header's info-panel button.
    ToggleInfoPanel,
    /// Unpin the pinned message with this server id (from the pin banner).
    Unpin(MsgId),
    /// The header's back button (single-pane layout): back to the chat list.
    Back,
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
            "Back to the chat list",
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
    crate::avatar::show(
        ui,
        state,
        center,
        avatar,
        (&c.name, c.id.as_str()),
        c.avatar_url.as_deref(),
    );
    let direct = matches!(c.kind, ConversationKind::Direct { .. });
    let buttons = match (chrome.compact, direct) {
        (true, true) => 2.0,
        (true, false) => 1.0,
        (false, true) => 4.0,
        (false, false) => 3.0,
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
    let subtitle = match &c.kind {
        ConversationKind::Group { member_count } => Some(ui.painter().layout_no_wrap(
            format!("{} {member_count} members", crate::icons::USER),
            crate::theme::regular(13.0),
            p.text_secondary,
        )),
        ConversationKind::Direct { .. } => None,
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
        ui.painter().galley(
            egui::pos2(text_left, y),
            subtitle,
            egui::Color32::PLACEHOLDER,
        );
    }

    actions.extend(header_buttons(ui, state, direct, chrome));
    actions
}

/// The header's icon buttons, right to left: info panel, search, then voice and video call
/// (1-1 chats) or add member (groups). Compact headers keep only the info panel and the call.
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
            "Hide conversation info"
        } else {
            "Show conversation info"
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
                "Search in this conversation: coming soon",
                false,
                false,
            );
        }
        if direct {
            let idle = state.call().is_none();
            let hint = if idle {
                "Voice call"
            } else {
                "A call is already running"
            };
            if icon_button(ui, crate::icons::PHONE, 32.0, hint, idle, false).clicked() {
                actions.push(ConversationAction::Call);
            }
            if chrome.compact {
                return;
            }
            icon_button(
                ui,
                crate::icons::VIDEO_CAMERA,
                32.0,
                "Video calls are not supported yet",
                false,
                false,
            );
        } else if !chrome.compact {
            icon_button(
                ui,
                crate::icons::USER_PLUS,
                32.0,
                "Add members: coming soon",
                false,
                false,
            );
        }
    });
    actions
}

/// The composer's widget id. It is the same for every conversation: the doc's IME note
/// (§3.1) asks for one persistent id so that refocusing does not reset a composition.
fn composer_id() -> Id {
    Id::unique("zalor-composer")
}

#[derive(Default)]
pub struct ConversationView {
    log: MessageLog,
    drafts: HashMap<ConvId, String>,
    pins: PinBanner,
    /// The open "who reacted" dialog.
    who: Option<WhoReacted>,
    /// A pinned message that is not loaded, shown from the pin's own copy.
    pin_preview: Option<(ConvId, PinnedMessage)>,
}

impl ConversationView {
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
            ui.add_space(6.0);
            if let Some(text) = self.composer(ui, conv) {
                actions.push(ConversationAction::Send(text));
            }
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
                    ui.weak("Earlier messages are on your phone.");
                    if running {
                        ui.spinner();
                        ui.weak("Syncing…");
                    } else if ui
                        .link("Sync messages from phone")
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
                        other => actions.push(ConversationAction::Log(other)),
                    }
                }
            });
        self.dialogs(ui.ctx(), state, conv);
        actions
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

    /// The composer (docs/ui-reference.md §2 S3): a toolbar row, then a frameless multi-line
    /// input with an emoji picker and a button that sends a quick 👍 while the draft is empty and
    /// the draft otherwise. Enter sends, Shift+Enter adds a line. Enter that commits an IME
    /// composition is left to the text edit.
    fn composer(&mut self, ui: &mut Ui, conv: &ConvId) -> Option<String> {
        let id = composer_id();
        let draft = self.drafts.entry(conv.clone()).or_default();
        let focused = ui.memory(|m| m.has_focus(id));
        let composing = TextEditState::load(ui.ctx(), id).is_some_and(|s| s.preedit().is_some());
        let enter = focused
            && !composing
            && ui.input_mut(|i| {
                i.modifiers.is_none() && i.consume_key(egui::Modifiers::NONE, Key::Enter)
            });
        let p = crate::theme::palette(ui);

        composer_toolbar(ui);
        let mut send = enter;
        let mut like = false;
        let mut picked = None;
        ui.horizontal(|ui| {
            let buttons = 2.0 * 34.0 + 8.0;
            let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
            let response = egui::ScrollArea::vertical()
                .id_salt("zalor-composer-scroll")
                .max_height(6.0 * row_height + 12.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(draft)
                            .id(id)
                            .hint_text("Type a message")
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::symmetric(4, 6))
                            .font(crate::theme::regular(15.0))
                            .desired_rows(1)
                            .desired_width(ui.available_width() - buttons),
                    )
                })
                .inner;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let empty = draft.trim().is_empty();
                let (icon, hint, color) = if empty {
                    (crate::icons::THUMBS_UP, "Send a like", None)
                } else {
                    (
                        crate::icons::PAPER_PLANE_RIGHT,
                        "Send (Enter)",
                        Some(p.primary),
                    )
                };
                if crate::widgets::icon_button_colored(ui, icon, 34.0, hint, true, false, color)
                    .clicked()
                {
                    if empty {
                        like = true;
                    } else {
                        send = true;
                    }
                    response.request_focus();
                }
                let emoji = crate::widgets::icon_button(
                    ui,
                    crate::icons::SMILEY,
                    34.0,
                    "Emoji",
                    true,
                    false,
                );
                egui::Popup::menu(&emoji)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .align(egui::RectAlign::TOP_END)
                    .show(|ui| {
                        if let Some(e) = crate::emoji_picker::grid(ui) {
                            picked = Some(e);
                        }
                    });
            });
        });
        if let Some(emoji) = picked {
            insert_at_cursor(ui.ctx(), id, draft, emoji);
        }
        if like {
            return Some("👍".to_owned());
        }
        if !send || draft.trim().is_empty() {
            return None;
        }
        Some(std::mem::take(draft))
    }
}

/// Inserts `text` into the composer's `draft` at its cursor (the end when it has none), moves
/// the cursor after it and focuses the composer.
fn insert_at_cursor(ctx: &egui::Context, id: Id, draft: &mut String, text: &str) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let chars = draft.chars().count();
    let at = state
        .cursor
        .char_range()
        .map_or(chars, |r| r.primary.index.0.min(chars));
    let byte = draft.char_indices().nth(at).map_or(draft.len(), |(b, _)| b);
    draft.insert_str(byte, text);
    let cursor = egui::text::CCursor::new(at + text.chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// The composer's toolbar row and the divider under it. Nothing here has a model command yet,
/// so the buttons are placeholders.
fn composer_toolbar(ui: &mut Ui) {
    let p = crate::theme::palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (icon, what) in [
            (crate::icons::STICKER, "Stickers"),
            (crate::icons::IMAGE, "Send a photo"),
            (crate::icons::PAPERCLIP, "Attach a file"),
        ] {
            crate::widgets::icon_button(
                ui,
                icon,
                32.0,
                &format!("{what}: coming soon"),
                false,
                false,
            );
        }
    });
    let rule = ui.available_rect_before_wrap();
    ui.painter().hline(
        rule.x_range(),
        rule.min.y + 2.0,
        egui::Stroke::new(1.0, p.divider),
    );
    ui.add_space(6.0);
}
