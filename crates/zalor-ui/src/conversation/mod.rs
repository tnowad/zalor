//! The conversation screen: header, [`MessageLog`] and composer.

pub(crate) mod away_bar;
pub(crate) mod chat_bg;
pub(crate) mod composer;
pub(crate) mod date_offer;
pub(crate) mod e2ee;
pub(crate) mod history_jump;
pub(crate) mod info_panel;
pub(crate) mod jump_buttons;
pub(crate) mod last_pos;
pub(crate) mod pin_banner;
pub(crate) mod presence;
pub(crate) mod sharing_ui;
pub(crate) mod special_chat;
pub(crate) mod vanish_ui;

use crate::i18n::{t, tf};
use crate::tokens::pad;
use egui::Ui;
use zalor_model::{ConvId, Conversation, ConversationKind, MsgId, PinnedMessage, State, UserId};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::composer::{Composer, ComposerOutput};
use crate::forward_dialog::{ForwardDialog, ForwardRequest};
use crate::group_tools::cards::PollAction;
use crate::input_mode;
use crate::member_dialog::AddMemberDialog;
use crate::message_log::{LogAction, MessageLog};
use crate::msg_dialogs::{MsgDialog, MsgRequest};
use crate::pin_banner::{PinAction, PinBanner};
use crate::reactions::WhoReacted;
use crate::search_bar::{Move, SearchBar};
use crate::seen_dialog::SeenDialog;
use crate::sticker_pack_dialog::StickerPackDialog;
use crate::tokens::{size, space, text};
use history_jump::HistoryJump;
use zalor_model::HistoryTarget;

#[derive(Clone, Debug, PartialEq)]
pub enum ConversationAction {
    /// The composer's output ([`crate::composer::apply`]).
    Composer(Box<ComposerOutput>),
    Log(LogAction),
    /// The user asked to sync the history from the phone (from the empty-chat notice).
    SyncFromPhone,
    /// Keep a reminder of the message `uid` at `at`, on this device.
    RemindAt {
        uid: u64,
        at: i64,
    },
    /// The call button of a 1-1 chat.
    Call,
    /// The video call button of a 1-1 chat.
    VideoCall,
    /// Search all of this chat that is stored on this device.
    SearchHistory {
        query: String,
        filter: zalor_model::search_filter::Filter,
    },
    /// Load the stored history back to a message or a day.
    LoadHistoryAt(zalor_model::HistoryTarget),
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
    /// The encryption notice under the header was closed; `true` when it said encryption was
    /// turned off.
    CloseSecurityNotice(bool),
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
    /// Narrow window: a smaller avatar and narrower margins.
    pub compact: bool,
    /// The in-chat search bar is open (the header's search button is lit).
    pub search_open: bool,
    /// The conversation has its window to itself: there is no info panel to open.
    pub alone: bool,
}

/// The header's height, with its divider as the last pixel row (the official client's divider
/// is on y=68 of the window, so the 1 px line sits in row 69 of the strip).
pub const HEADER_HEIGHT: f32 = 69.0;
/// [`HEADER_HEIGHT`], more where enlarged text needs it.
fn header_height(ui: &Ui) -> f32 {
    let row = |font: egui::FontId| ui.fonts_mut(|f| f.row_height(&font));
    let name = row(crate::theme::semibold(text::TITLE));
    let subtitle = row(crate::theme::regular(text::BODY));
    HEADER_HEIGHT.max((name + NAME_GAP + subtitle + 2.0 * space::M).ceil())
}

/// The divider and tag icon after a group's member count.
const TAG_ROOM: f32 = 24.0;
/// The gap between the name and the subtitle under it.
const NAME_GAP: f32 = 4.5;
const HEADER_AVATAR: f32 = size::AVATAR;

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
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        let button = egui::Rect::from_center_size(
            egui::pos2(rect.min.x + side / 2.0, rect.center().y),
            egui::Vec2::splat(side),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        if IconButton::new(crate::icons::CARET_LEFT, t("conv.back"))
            .show(&mut child)
            .clicked()
        {
            actions.push(ConversationAction::Back);
        }
        rect.min.x += side + space::M;
    }
    // With enlarged text in a narrow window the name needs the avatar's place; what a press
    // on the avatar does is in the header's other buttons too.
    let avatar = match chrome.compact {
        true if crate::theme::text_scale() > 1.3 => 0.0,
        true => 40.0,
        false => HEADER_AVATAR,
    };
    if avatar > 0.0 {
        let center = egui::pos2(rect.min.x + avatar / 2.0, rect.center().y);
        crate::special_chat::avatar(ui, state, c, center, avatar);
        crate::presence::dot_for(ui, state, c, center, avatar);
        actions.extend(avatar_click(ui, c, center, avatar));
    }
    let direct = matches!(c.kind, ConversationKind::Direct { .. });
    // Ringing needs the main window.
    let calls = has_calls(c) && !crate::host::on_surface(ui.ctx());
    let text_left = rect.min.x + if avatar > 0.0 { avatar + 12.0 } else { 0.0 };
    // Room for the end-to-end encryption lock after the name.
    let lock_room = if state.e2ee(&c.id).is_some() {
        24.0
    } else {
        0.0
    };
    let name_min = if chrome.compact {
        NAME_MIN_WIDTH_COMPACT
    } else {
        NAME_MIN_WIDTH
    };
    // An enlarged name keeps more, and the buttons move into the menu sooner.
    let name_min = name_min * crate::theme::text_scale().max(1.0);
    let room = rect.max.x - text_left - space::M - lock_room - name_min;
    let tools = HeaderTools::fit(ui.ctx(), direct, calls, chrome, room);
    let text_width = (rect.max.x - tools.width - text_left - space::M - lock_room).max(40.0);
    let mut name =
        crate::emoji_art::single_line(&c.name, crate::theme::semibold(text::TITLE), p.text);
    name.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
    let name = ui.painter().layout_job(name);
    let live = crate::presence::header_line(state, c, crate::time_fmt::now());
    let subtitle = match (&live, &c.kind) {
        // A group's typing line names people, maybe with emoji.
        (Some((said, typing)), _) => {
            let mut job = crate::presence::text_job(
                said,
                &egui::TextFormat::simple(
                    crate::theme::regular(text::SMALL),
                    if *typing { p.primary } else { p.text_secondary },
                ),
            );
            // The typing line must end before the header's buttons.
            job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
            Some(ui.painter().layout_job(job))
        }
        (None, ConversationKind::Group { member_count }) => {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                crate::icons::USER,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(size::ICON),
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
                    font_id: crate::theme::regular(text::BODY),
                    color: p.text,
                    valign: egui::Align::Center,
                    ..egui::TextFormat::default()
                },
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
            let mut shown = ui.painter().layout_job(job.clone());
            // Where the words do not fit, the person and the number say it.
            if shown.elided {
                job.text.truncate(crate::icons::USER.len());
                job.sections.truncate(1);
                job.append(
                    &format!(" {member_count}"),
                    0.0,
                    egui::TextFormat {
                        font_id: crate::theme::regular(text::BODY),
                        color: p.text,
                        valign: egui::Align::Center,
                        ..egui::TextFormat::default()
                    },
                );
                shown = ui.painter().layout_job(job);
            }
            Some(shown)
        }
        (None, ConversationKind::Direct { .. }) => crate::special_chat::subtitle(c).map(|s| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                s.to_owned(),
                crate::theme::regular(text::SMALL),
                p.text_secondary,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
            ui.painter().layout_job(job)
        }),
    };
    let title_at = egui::Rect::from_min_size(
        egui::pos2(text_left, rect.min.y),
        egui::vec2(text_width.max(1.0), rect.height()),
    );
    crate::components::say(ui, ui.scope_id().with("chat-title"), title_at, || {
        let name = crate::describe::name(&c.name);
        match (&subtitle, &c.kind) {
            // In words, also where only the number fits on screen.
            (_, ConversationKind::Group { member_count }) if live.is_none() => {
                let count = tf("conv.members", &[("n", &member_count.to_string())]);
                format!("{name}, {count}")
            }
            (Some(subtitle), _) => format!("{name}, {}", subtitle.text().trim()),
            (None, _) => name,
        }
    });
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
        if live.is_none()
            && matches!(c.kind, ConversationKind::Group { .. })
            && subtitle.size().x + TAG_ROOM <= text_width
        {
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

    // Nobody to ring: a community hides its members and names no owner or deputy to us.
    let restricted = state.community_restricted(&c.id) && state.callable_admins(&c.id).is_empty();
    actions.extend(header_buttons(
        ui, state, direct, &tools, restricted, chrome,
    ));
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
    let avatar = ui
        .interact(
            hit,
            ui.scope_id().with("header-avatar"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("chat.view_profile"));
    crate::components::named(&avatar, || t("chat.view_profile").to_owned());
    avatar.clicked().then(|| {
        ConversationAction::Contacts(crate::contacts::ContactsAction::Profile(peer.clone()))
    })
}

/// Whether the header offers voice and video calls: in 1-1 chats and groups (a group call goes
/// to the whole group), not in the "send to me" cloud chat.
fn has_calls(c: &Conversation) -> bool {
    c.special != zalor_model::SpecialChat::MyCloud
}

/// The room the name keeps before header buttons move into the "more" menu: a Vietnamese full
/// name ("Nguyễn Thị Minh Khai"). A phone's header keeps less, or it would have neither the
/// call buttons nor the details toggle left.
const NAME_MIN_WIDTH: f32 = 180.0;
const NAME_MIN_WIDTH_COMPACT: f32 = 120.0;
/// Between two header buttons.
const TOOL_GAP: f32 = 3.0;

/// One of the header's actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderTool {
    Info,
    Search,
    AddMember,
    Call,
    Video,
}

/// Which actions have their own button in the header and which are in its "more" menu.
struct HeaderTools {
    /// Right to left.
    shown: Vec<HeaderTool>,
    more: Vec<HeaderTool>,
    /// What the buttons take.
    width: f32,
}

impl HeaderTools {
    /// The actions of a chat in `room` points: all of them when they fit, else those used most
    /// and a "more" button.
    fn fit(ctx: &egui::Context, direct: bool, calls: bool, chrome: Chrome, room: f32) -> Self {
        use HeaderTool::{AddMember, Call, Info, Search, Video};
        let pitch = input_mode::target(ctx, size::CONTROL) + TOOL_GAP;
        let has = |tool: &HeaderTool| match tool {
            Call | Video => calls,
            AddMember => !direct,
            Info => !chrome.alone,
            Search => true,
        };
        let mut shown: Vec<_> = [Info, Search, AddMember, Call, Video]
            .into_iter()
            .filter(has)
            .collect();
        let mut more = Vec::new();
        #[expect(clippy::cast_precision_loss, reason = "five buttons")]
        if shown.len() as f32 * pitch > room {
            // Room for the "more" button itself comes first.
            let mut left = room - pitch;
            let mut keep = Vec::new();
            // A narrow header keeps the way to the details before the second way to ring.
            let order = if chrome.compact {
                [Call, Info, Video, Search, AddMember]
            } else {
                [Call, Video, Info, Search, AddMember]
            };
            for tool in order {
                if !has(&tool) {
                    continue;
                }
                if left >= pitch {
                    left -= pitch;
                    keep.push(tool);
                } else {
                    left = 0.0;
                }
            }
            more = shown
                .iter()
                .copied()
                .filter(|t| !keep.contains(t))
                .collect();
            shown.retain(|t| keep.contains(t));
        }
        #[expect(clippy::cast_precision_loss, reason = "five buttons")]
        let width = (shown.len() + usize::from(!more.is_empty())) as f32 * pitch;
        Self { shown, more, width }
    }
}

/// How one header action looks now: glyph or picture name, label, whether it can be used and
/// whether it is on.
struct ToolLook {
    icon: &'static str,
    label: &'static str,
    enabled: bool,
    active: bool,
}

fn tool_look(
    tool: HeaderTool,
    state: &State,
    direct: bool,
    restricted: bool,
    chrome: Chrome,
) -> ToolLook {
    let idle = state.call().is_none() && !restricted;
    let call_hint = |direct_key, group_key| match idle {
        false if restricted => t("conv.call_admins_only"),
        false => t("conv.call_running"),
        true if direct => t(direct_key),
        true => t(group_key),
    };
    let (icon, label, enabled, active) = match tool {
        HeaderTool::Info => (
            crate::icons::SIDEBAR_SIMPLE,
            if chrome.info_open {
                t("conv.hide_info")
            } else {
                t("conv.show_info")
            },
            true,
            chrome.info_open,
        ),
        HeaderTool::Search => (
            crate::icons::MAGNIFYING_GLASS,
            t("chat.search_hint"),
            true,
            chrome.search_open,
        ),
        HeaderTool::AddMember => (crate::icons::USERS, t("info.add_members"), true, false),
        // A group call goes to the whole group (`docs/re/calls.md` §10).
        HeaderTool::Call => (
            crate::icons::PHONE,
            call_hint("conv.voice_call", "group_call.voice_call"),
            idle,
            false,
        ),
        HeaderTool::Video => (
            crate::icons::VIDEO_CAMERA,
            call_hint("conv.video_call", "group_call.video_call"),
            idle,
            false,
        ),
    };
    ToolLook {
        icon,
        label,
        enabled,
        active,
    }
}

impl HeaderTool {
    fn action(self) -> ConversationAction {
        match self {
            Self::Info => ConversationAction::ToggleInfoPanel,
            Self::Search => ConversationAction::ToggleSearch,
            Self::AddMember => ConversationAction::AddMember,
            Self::Call => ConversationAction::Call,
            Self::Video => ConversationAction::VideoCall,
        }
    }
}

/// The header's icon buttons, right to left: info panel, search, add member (groups), voice and
/// video call (not the cloud chat). What does not fit beside the name is in a "more" menu at
/// their left. The official client's header has thin, 20 px icons.
fn header_buttons(
    ui: &mut Ui,
    state: &State,
    direct: bool,
    tools: &HeaderTools,
    restricted: bool,
    chrome: Chrome,
) -> Vec<ConversationAction> {
    use crate::widgets::{paint_panel_toggle, paint_users_plus};
    let mut actions = Vec::new();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = TOOL_GAP;
        for &tool in &tools.shown {
            let look = tool_look(tool, state, direct, restricted, chrome);
            let panel = |p: &egui::Painter, c, color| paint_panel_toggle(p, c, color);
            let users = |p: &egui::Painter, c, color| paint_users_plus(p, c, 20.0, color);
            let button = match tool {
                HeaderTool::Info => IconButton::painted(look.label, &panel),
                HeaderTool::AddMember => IconButton::painted(look.label, &users),
                HeaderTool::Search => IconButton::new(look.icon, look.label).thin(20.0),
                HeaderTool::Call | HeaderTool::Video => IconButton::new(look.icon, look.label),
            };
            if button
                .enabled(look.enabled)
                .active(look.active)
                .show(ui)
                .clicked()
            {
                actions.push(tool.action());
            }
        }
        if tools.more.is_empty() {
            return;
        }
        let more = IconButton::new(crate::icons::DOTS_THREE, t("common.more")).show(ui);
        // Its own id: the button's changes with the number of buttons before it, which would
        // close the menu when the window or the input mode changes.
        let menu = egui::Popup::menu(&more).id(egui::Id::unique("zalor-conv-header-more"));
        menu.show(|ui| {
            crate::components::menu_body(ui, |ui| {
                for &tool in &tools.more {
                    let look = tool_look(tool, state, direct, restricted, chrome);
                    let clicked = ui
                        .add_enabled_ui(look.enabled, |ui| {
                            crate::components::menu::toggle(ui, look.active, look.icon, look.label)
                                .clicked()
                        })
                        .inner;
                    if clicked {
                        actions.push(tool.action());
                        ui.close();
                    }
                }
            });
        });
    });
    actions
}

#[derive(Default)]
pub struct ConversationView {
    log: MessageLog,
    composer: Composer,
    pins: PinBanner,
    /// "Since you were away" ([`away_bar`]).
    away: away_bar::AwayBar,
    /// The open "who reacted" dialog.
    who: Option<WhoReacted>,
    /// A pinned message that is not loaded, shown from the pin's own copy.
    pin_preview: Option<(ConvId, PinnedMessage)>,
    /// The in-chat search bar.
    search: SearchBar,
    /// Pinned messages and days that are being loaded to scroll to.
    history_jump: HistoryJump,
    forward: Option<ForwardDialog>,
    /// Waiting for the confirmation that a copy won't be encrypted.
    leaving: Option<crate::e2ee::Leaving>,
    add_members: Option<AddMemberDialog>,
    seen: Option<SeenDialog>,
    /// "Message detail" or the report of a message.
    msg_dialog: Option<MsgDialog>,
    place: Option<crate::place_ui::PlaceDialog>,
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

        // The divider under the header is a shade darker than the other dividers in light.
        let divider = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.visuals_mut().widgets.noninteractive.bg_stroke.color =
            crate::theme::palette(ui).header_divider;
        egui::Panel::top("zalor-conv-header")
            .exact_size(header_height(ui))
            .frame(
                egui::Frame::new()
                    .fill(crate::theme::palette(ui).surface)
                    .inner_margin(egui::Margin::symmetric(
                        if chrome.compact { pad::M } else { pad::XL },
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
                        .inner_margin(egui::Margin::symmetric(0, pad::S)),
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
                Move::LoadUntil(id) => actions.push(ConversationAction::LoadHistoryAt(
                    HistoryTarget::Message(id),
                )),
                Move::SearchStored(query, filter) => {
                    actions.push(ConversationAction::SearchHistory { query, filter });
                }
                Move::PickDate => self.history_jump.pick_date(conv),
            }
        }
        if let Some(step) = self.history_jump.show(ui.ctx(), state, conv, &mut self.log) {
            match step {
                history_jump::Step::Load(target) => {
                    actions.push(ConversationAction::LoadHistoryAt(target));
                }
                history_jump::Step::Missing(msg) => self.show_pin_copy(state, conv, &msg),
            }
        }
        self.log.set_highlight(self.search.highlight());
        crate::e2ee::notice(ui, state, conv);
        {
            use crate::diagnostics::hints::{self, Hint};
            if hints::armed(ui.ctx(), Hint::Message) {
                egui::Panel::top("zalor-message-hint")
                    .show_separator_line(false)
                    .show(ui, |ui| hints::show(ui, Hint::Message));
            }
        }
        if let Some(uid) = self.away.show(ui, state, conv) {
            self.log.jump_to(uid);
        }

        // Under a keyboard enlarged text leaves the messages no room: the pins, which the
        // chat's details list too, give up theirs.
        let cramped = ui.ctx().content_rect().height() < 420.0 && crate::theme::text_scale() > 1.3;
        if PinBanner::has_pins(state, conv) && !cramped {
            // A white card on the page background: 6 px at the sides, 5 px above and below.
            let pin_actions = egui::Panel::top("zalor-pin-banner")
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(crate::theme::palette(ui).page_bg)
                        .inner_margin(egui::Margin::symmetric(pad::S, pad::S)),
                )
                .show(ui, |ui| self.pins.show(ui, state, conv))
                .inner;
            for action in pin_actions {
                match action {
                    PinAction::Open(msg) => self.open_pin(state, conv, &msg, &mut actions),
                    PinAction::Unpin(msg) => actions.push(ConversationAction::Unpin(msg)),
                    PinAction::ToTop(msg) => actions.push(ConversationAction::PinToTop(msg)),
                }
            }
        }

        if let Some(offer) = date_offer::wanted(ui.ctx(), state, conv) {
            let pressed = egui::Panel::top("zalor-date-offer")
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(crate::theme::palette(ui).page_bg)
                        .inner_margin(egui::Margin::symmetric(pad::M, pad::XXS)),
                )
                .show(ui, |ui| date_offer::show(ui, conv, offer))
                .inner;
            if let date_offer::Pressed::Keep(offer) = pressed {
                actions.push(ConversationAction::RemindAt {
                    uid: offer.uid,
                    at: offer.at,
                });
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
                ui.add_space(space::XS);
                ui.horizontal_wrapped(|ui| {
                    crate::components::note::muted(ui, t("conv.earlier_on_phone"));
                    if running {
                        ui.spinner();
                        crate::components::note::muted(ui, t("conv.syncing"));
                    } else if Button::text(t("conv.sync_phone"))
                        .show(ui)
                        .on_hover_text(t("chat.sync_phone_tip"))
                        .clicked()
                    {
                        actions.push(ConversationAction::SyncFromPhone);
                    }
                });
                ui.add_space(space::XS);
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
        self.confirm_leaving(ui.ctx(), state, conv, actions)
    }

    /// Holds back what would leave end-to-end encryption until the person agrees.
    fn confirm_leaving(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        conv: &ConvId,
        actions: Vec<ConversationAction>,
    ) -> Vec<ConversationAction> {
        let mut through = Vec::with_capacity(actions.len());
        for action in actions {
            match crate::e2ee::Leaving::hold(state, conv, action) {
                Ok(action) => through.push(action),
                Err(leaving) => self.leaving = Some(*leaving),
            }
        }
        if let Some(leaving) = self.leaving.take() {
            let (waiting, agreed) = leaving.ask(ctx, conv);
            self.leaving = waiting;
            through.extend(agreed);
        }
        through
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

    /// Opens the forward dialog for several messages of `conv` (the storage view's selection).
    pub fn open_forward_many(&mut self, conv: ConvId, uids: Vec<u64>) {
        self.forward = ForwardDialog::many(conv, uids);
    }

    /// Whether the in-chat search bar is open.
    pub fn search_open(&self) -> bool {
        self.search.is_open()
    }

    pub fn close_search(&mut self) {
        self.search.close();
    }

    /// The composer's lists and voice recording, for Back.
    pub fn composer(&self) -> &Composer {
        &self.composer
    }

    /// The server id of the message the log of `conv` is held at, and how far below its top;
    /// `None` at the newest message.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn place(&self, conv: &ConvId, state: &zalor_model::State) -> Option<(String, f32)> {
        self.log.place(conv, state)
    }

    /// Scrolls the log of `conv` there when it is next drawn.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn resume_at(&mut self, conv: &ConvId, message: String, delta: f32) {
        self.log.resume_at(conv, message, delta);
    }

    pub fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    /// Whether the open chat's newest message is in view ([`MessageLog::at_newest`]).
    pub(crate) fn at_newest(&self, conv: &ConvId) -> bool {
        self.log.at_newest(conv)
    }

    /// Opens or closes the in-chat search bar.
    pub fn toggle_search(&mut self) {
        self.search.toggle();
    }

    /// Goes to a pinned message: scrolls to it, loading it from this device first when needed;
    /// else shows the pin's copy. A pinned poll opens its details, a note shows its text.
    fn open_pin(
        &mut self,
        state: &State,
        conv: &ConvId,
        msg: &MsgId,
        actions: &mut Vec<ConversationAction>,
    ) {
        if let Some((_, poll)) = zalor_model::topic_pin(msg) {
            let Some(poll) = poll else {
                return self.show_pin_copy(state, conv, msg);
            };
            let loaded = state.group_tools().board(conv).and_then(|b| b.poll(poll));
            let load = loaded.is_none().then_some(PollAction::Load);
            for action in load.into_iter().chain([PollAction::Details]) {
                actions.push(ConversationAction::Log(LogAction::Poll { poll, action }));
            }
            return;
        }
        match state.messages(conv).and_then(|w| w.by_server_id(msg)) {
            Some(m) => self.log.jump_to(m.uid),
            None => self.history_jump.find_message(conv, msg),
        }
    }

    /// The pinned message is not on this device either.
    fn show_pin_copy(&mut self, state: &State, conv: &ConvId, msg: &MsgId) {
        if let Some(pin) = state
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
        if let Some(wanted) = crate::place_ui::PlaceDialog::wanted(ctx, state, conv) {
            self.place = Some(wanted);
        }
        if let Some(dialog) = &mut self.place
            && dialog.show(ctx, state, conv)
        {
            self.place = None;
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

#[cfg(test)]
#[path = "conversation_size_tests.rs"]
mod size_tests;
