//! The conversation screen: header, [`MessageLog`] and composer.

use egui::Ui;
use zalor_model::{ConvId, Conversation, ConversationKind, State};

use crate::composer::{Composer, ComposerOutput};
use crate::message_log::{LogAction, MessageLog};

#[derive(Clone, Debug, PartialEq)]
pub enum ConversationAction {
    /// The composer's output ([`crate::composer::apply`]).
    Composer(ComposerOutput),
    Log(LogAction),
    /// The user asked to sync the history from the phone (from the empty-chat notice).
    SyncFromPhone,
    /// The call button of a 1-1 chat.
    Call,
    /// The header's info-panel button.
    ToggleInfoPanel,
}

const HEADER_HEIGHT: f32 = 68.0;
const HEADER_AVATAR: f32 = 48.0;

/// The header (docs/ui-reference.md §2 S3): avatar, name and subtitle, then icon buttons: voice
/// and video call (1-1 chats), add member (groups), search and the info-panel toggle.
fn header(
    ui: &mut Ui,
    state: &State,
    c: &Conversation,
    info_open: bool,
) -> Vec<ConversationAction> {
    let mut actions = Vec::new();
    let p = crate::theme::palette(ui);
    let rect = ui.max_rect();
    let center = egui::pos2(rect.min.x + HEADER_AVATAR / 2.0, rect.center().y);
    crate::avatar::show(
        ui,
        state,
        center,
        HEADER_AVATAR,
        (&c.name, c.id.as_str()),
        c.avatar_url.as_deref(),
    );
    let direct = matches!(c.kind, ConversationKind::Direct { .. });
    let buttons = if direct { 4.0 } else { 3.0 } * 40.0;
    let text_left = rect.min.x + HEADER_AVATAR + 12.0;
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

    actions.extend(header_buttons(ui, state, direct, info_open));
    actions
}

/// The header's icon buttons, right to left: info panel, search, then voice and video call
/// (1-1 chats) or add member (groups).
fn header_buttons(
    ui: &mut Ui,
    state: &State,
    direct: bool,
    info_open: bool,
) -> Vec<ConversationAction> {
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
        icon_button(
            ui,
            crate::icons::MAGNIFYING_GLASS,
            32.0,
            "Search in this conversation: coming soon",
            false,
            false,
        );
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
            icon_button(
                ui,
                crate::icons::VIDEO_CAMERA,
                32.0,
                "Video calls are not supported yet",
                false,
                false,
            );
        } else {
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

#[derive(Default)]
pub struct ConversationView {
    log: MessageLog,
    composer: Composer,
}

impl ConversationView {
    /// Shows `text` under the composer (a composer action's notice).
    pub fn composer_notice(&mut self, text: String) {
        self.composer.set_notice(text);
    }

    /// Shows `conv`. `info_open` is whether the info panel is shown (the header's toggle).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        info_open: bool,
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
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ui, |ui| actions.extend(header(ui, state, c, info_open)));

        egui::Panel::bottom("zalor-composer-panel").show(ui, |ui| {
            ui.add_space(6.0);
            actions.extend(
                self.composer
                    .show(ui, state, conv)
                    .into_iter()
                    .map(ConversationAction::Composer),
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
        actions
    }
}
