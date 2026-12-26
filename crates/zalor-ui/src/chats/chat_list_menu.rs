//! The chat list's row menu and the dialogs behind it: what the right-click menu offers for a
//! conversation (pin, labels, mark unread, nickname, add to group, mute, "Other", hide, delete,
//! unfriend or leave group, report), the delete confirmation and the label manager
//! (`docs/re/chat-list-actions.md` §1, §7). The extras' dialogs are in [`crate::row_dialogs`].
//!
//! Mute is in the same menu, kept by the settings ([`crate::mute`]).

use egui::{Color32, Context, RichText, Role, Sense, Ui, WidgetInfo, vec2};
use zalor_model::list_actions::LABEL_COLORS;
use zalor_model::{ChatTab, Command, ConvId, Label, State, Timestamp};

use crate::components::button::Button;
use crate::components::dialog::{self, Choice, ConfirmDialog};
use crate::components::switch::Switch;
use crate::components::text_field::TextField;
use crate::components::{focus_ring, menu, menu_body};
use crate::i18n::t;
use crate::icons;
use crate::mute::{MuteChoice, MuteRequest};
use crate::row_dialogs::Extra;
use crate::tokens::{radius, size, space, text};
use crate::{input_mode, modal, theme};

/// What the user asked of the chat list. [`apply`] turns it into model changes and commands.
#[derive(Clone, PartialEq, Eq)]
pub enum ListIntent {
    Pin(ConvId, bool),
    MarkUnread(ConvId, bool),
    /// `true` moves to "Other", `false` back to "Focused".
    Archive(ConvId, bool),
    Hide(ConvId, bool),
    Delete(ConvId),
    Assign(ConvId, Option<i64>),
    /// One label (or none) for several conversations.
    AssignMany(Vec<ConvId>, Option<i64>),
    CreateLabel {
        text: String,
        color: String,
    },
    EditLabel {
        id: i64,
        text: String,
        color: String,
    },
    DeleteLabel(i64),
    /// Read the hidden chats again, after that failed.
    RetryHidden,
    /// Show the chats without knowing which are hidden, after that failed.
    ShowAnyway,
    /// One action on several chats, with "Undo" ([`crate::reversal`]).
    Bulk(Bulk, Vec<ConvId>),
}

/// What [`ListIntent::Bulk`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bulk {
    Read,
    Label(Option<i64>),
    /// Into the local archive, or out of it.
    Archive(bool),
    /// Into a folder's chosen chats, or out of them.
    Folder(u32, bool),
    /// To "Other", or back to "Focused".
    MoveTab(bool),
    Unsnooze,
    Mute(MuteChoice),
}

zalo_redact::redacted_debug!(
    enum ListIntent {
        Pin,
        MarkUnread,
        Archive,
        Hide,
        Delete,
        Assign,
        AssignMany,
        CreateLabel,
        EditLabel,
        DeleteLabel,
        RetryHidden,
        ShowAnyway,
        Bulk,
    }
);

/// Applies `intent` to the model and returns the command to send.
pub fn apply(state: &mut State, intent: ListIntent, now: Timestamp) -> Option<Command> {
    match intent {
        ListIntent::RetryHidden => state.retry_hidden(),
        ListIntent::ShowAnyway => {
            state.show_chats_anyway();
            None
        }
        ListIntent::Pin(c, pin) => state.pin_conversation(&c, pin, now),
        ListIntent::MarkUnread(c, unread) => state.mark_unread(&c, unread),
        ListIntent::Archive(c, archive) => state.archive_conversation(&c, archive),
        ListIntent::Hide(c, hide) => state.hide_conversation(&c, hide),
        ListIntent::Delete(c) => state.delete_conversation(&c),
        ListIntent::Assign(c, label) => state.assign_label(&c, label),
        ListIntent::AssignMany(c, label) => state.assign_label_many(&c, label),
        ListIntent::CreateLabel { text, color } => state.create_label(&text, &color, now),
        ListIntent::EditLabel { id, text, color } => {
            state.edit_label(id, Some(&text), Some(&color))
        }
        ListIntent::DeleteLabel(id) => state.delete_label(id),
        // Run by [`crate::reversal::run`], which keeps the way back.
        ListIntent::Bulk(..) => None,
    }
}

/// One entry of the row menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Action {
        label: &'static str,
        intent: ListIntent,
    },
    /// Asks before deleting.
    ConfirmDelete(ConvId),
    /// The label picker: every label, "no label", and the manager.
    Labels,
    /// The mute durations, or "turn notifications on" for a muted conversation.
    Mute {
        muted: bool,
    },
    /// An entry that opens a dialog: nickname, add to group, unfriend, report.
    Extra(Extra),
    /// Opens the snooze dialog.
    Snooze(ConvId),
    /// The user's folders, each ticked while the chat was put there by hand.
    Folders,
    /// Leave a group: opens the confirmation of `group_admin`.
    LeaveGroup(ConvId),
    Separator,
}

/// What the menu offers for `conv`, in the official order (`docs/re/chat-list-actions.md` §1):
/// pin | label, read mark, nickname | add to group, mute, the tab, hide, delete | unfriend or
/// leave group, report. Archive, snooze and folders stand with the tab, apart from the rest. `muted` is whether `conv` is muted now.
pub fn menu_items(state: &State, conv: &ConvId, muted: bool) -> Vec<MenuItem> {
    let Some(c) = state.conversation(conv) else {
        return Vec::new();
    };
    let action = |label, intent| MenuItem::Action { label, intent };
    let mut items = Vec::new();
    // Pin is offered when there is something to pin (a last message), as in the official menu.
    if c.is_pinned() {
        items.push(action(
            t("list.unpin"),
            ListIntent::Pin(conv.clone(), false),
        ));
    } else if c.last_message.is_some() || c.special == zalor_model::SpecialChat::MyCloud {
        items.push(action(t("list.pin"), ListIntent::Pin(conv.clone(), true)));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::Labels);
    if c.has_unread() {
        items.push(action(
            t("list.mark_read"),
            ListIntent::MarkUnread(conv.clone(), false),
        ));
    } else {
        items.push(action(
            t("list.mark_unread"),
            ListIntent::MarkUnread(conv.clone(), true),
        ));
    }
    // People you can name, add to a group or unfriend: a 1-1 chat with someone who is not a
    // stranger, "My Cloud" or an Official Account.
    let person = !c.is_group() && !c.stranger && c.special == zalor_model::SpecialChat::None;
    if person {
        items.push(MenuItem::Extra(Extra::Nickname));
    }
    items.push(MenuItem::Separator);
    if person {
        items.push(MenuItem::Extra(Extra::AddToGroup));
    }
    items.push(MenuItem::Mute { muted });
    // Where the chat is listed, apart from the two above and from what takes it away.
    items.push(MenuItem::Separator);
    if state.privacy().separate_tabs() {
        items.push(match c.tab {
            ChatTab::Focused => action(
                t("list.move_other"),
                ListIntent::Archive(conv.clone(), true),
            ),
            ChatTab::Other => action(
                t("list.move_focused"),
                ListIntent::Archive(conv.clone(), false),
            ),
        });
    }
    if !state.is_hidden(conv) {
        let archived = state.is_archived(conv);
        let label = if archived {
            t("list.unarchive")
        } else {
            t("list.archive")
        };
        let bulk = |b| ListIntent::Bulk(b, vec![conv.clone()]);
        items.push(action(label, bulk(Bulk::Archive(!archived))));
        if state.snoozed_until(conv).is_some() {
            items.push(action(t("snooze.cancel"), bulk(Bulk::Unsnooze)));
        }
        items.push(MenuItem::Snooze(conv.clone()));
        if !state.arrangement().folders.is_empty() {
            items.push(MenuItem::Folders);
        }
    }
    items.push(MenuItem::Separator);
    if state.is_hidden(conv) {
        items.push(action(
            t("list.unhide"),
            ListIntent::Hide(conv.clone(), false),
        ));
    } else {
        items.push(action(t("list.hide"), ListIntent::Hide(conv.clone(), true)));
    }
    if c.last_message.is_some() {
        items.push(MenuItem::ConfirmDelete(conv.clone()));
    }
    // The last group, as the official menu: Unfriend (people) or Leave group (groups), Report.
    let group = c.is_group();
    let reportable = c.special != zalor_model::SpecialChat::MyCloud;
    if person || group || reportable {
        items.push(MenuItem::Separator);
    }
    if person {
        items.push(MenuItem::Extra(Extra::Unfriend));
    }
    if group {
        items.push(MenuItem::LeaveGroup(conv.clone()));
    }
    if reportable {
        items.push(MenuItem::Extra(Extra::Report));
    }
    items
}

/// What the row menu asked for besides intents.
#[derive(Default)]
pub struct MenuOutput {
    pub intents: Vec<ListIntent>,
    /// Mute choices; mutes are the settings' ([`crate::mute`]), not the model's.
    pub mutes: Vec<MuteRequest>,
    pub confirm_delete: Option<ConvId>,
    pub manage_labels: bool,
    /// "Select conversations", starting with this one.
    pub select: Option<ConvId>,
    /// Mark or unmark as a quick contact.
    pub favorite: Option<ConvId>,
    /// "Open in a new window".
    pub window: Option<ConvId>,
    /// A dialog entry that was clicked, with its conversation.
    pub extra: Option<(Extra, ConvId)>,
}

/// What stands in front of an [`MenuItem::Action`].
fn intent_icon(intent: &ListIntent) -> &'static str {
    match intent {
        ListIntent::Pin(..) => icons::PUSH_PIN,
        ListIntent::MarkUnread(_, false) => icons::CHECK,
        ListIntent::MarkUnread(_, true) => icons::CHAT_CIRCLE_DOTS,
        ListIntent::Hide(..) => icons::LOCK,
        ListIntent::Bulk(Bulk::Unsnooze, _) => icons::ALARM,
        ListIntent::Bulk(Bulk::Archive(_), _) => icons::DOWNLOAD_SIMPLE,
        _ => icons::SQUARES_FOUR,
    }
}

/// Draws the row menu into the context-menu `ui`.
pub fn show_menu(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    (muted, favorite): (bool, bool),
    out: &mut MenuOutput,
) {
    ui.set_min_width(190.0);
    // A hidden chat stays behind its PIN, in the main window.
    if (cfg!(not(any(target_arch = "wasm32", target_os = "android")))
        || crate::host::windows::offered())
        && !state.is_hidden(conv)
        && menu::entry(ui, icons::ARROW_SQUARE_OUT, t("list.open_window")).clicked()
    {
        out.window = Some(conv.clone());
        ui.close();
    }
    let label = if favorite {
        t("list.favorite_remove")
    } else {
        t("list.favorite_add")
    };
    if menu::entry(ui, icons::STAR, label).clicked() {
        out.favorite = Some(conv.clone());
        ui.close();
    }
    if menu::entry(ui, icons::CHECKS, t("select.menu")).clicked() {
        out.select = Some(conv.clone());
        ui.close();
    }
    for item in menu_items(state, conv, muted) {
        match item {
            MenuItem::Separator => {
                ui.separator();
            }
            MenuItem::Action { label, intent } => {
                if menu::entry(ui, intent_icon(&intent), label).clicked() {
                    out.intents.push(intent);
                    ui.close();
                }
            }
            MenuItem::ConfirmDelete(c) => {
                if menu::danger(ui, icons::X, t("list.delete")).clicked() {
                    out.confirm_delete = Some(c);
                    ui.close();
                }
            }
            MenuItem::Extra(extra) => {
                let label = t(extra.label_key());
                let clicked = match extra {
                    Extra::Nickname => menu::entry(ui, icons::PENCIL_SIMPLE, label),
                    Extra::AddToGroup => menu::entry(ui, icons::USER_PLUS, label),
                    Extra::Unfriend => menu::danger(ui, icons::USER, label),
                    Extra::Report => menu::danger(ui, icons::WARNING_CIRCLE, label),
                }
                .clicked();
                if clicked {
                    out.extra = Some((extra, conv.clone()));
                    ui.close();
                }
            }
            MenuItem::LeaveGroup(c) => {
                if menu::danger(ui, icons::SIGN_OUT, t("gadmin.row_leave")).clicked() {
                    crate::group_admin::request(ui.ctx(), crate::group_admin::Request::Leave(c));
                    ui.close();
                }
            }
            MenuItem::Labels => label_submenu(ui, state, conv, out),
            MenuItem::Snooze(c) => {
                if menu::entry(ui, icons::ALARM, t("snooze.menu")).clicked() {
                    crate::snooze::request(ui.ctx(), c, None);
                    ui.close();
                }
            }
            MenuItem::Folders => folder_submenu(ui, state, conv, out),
            MenuItem::Mute { muted: true } => {
                if menu::entry(ui, icons::BELL, t("mute.turn_on")).clicked() {
                    out.mutes.push(MuteRequest {
                        conv: conv.as_str().to_owned(),
                        choice: None,
                        exceptions: None,
                    });
                    ui.close();
                }
                let group = state
                    .conversation(conv)
                    .is_some_and(zalor_model::Conversation::is_group);
                exception_menu(ui, conv, group, out);
            }
            MenuItem::Mute { muted: false } => {
                menu::submenu(ui, icons::BELL_SLASH, t("mute.mute"), |ui| {
                    menu_body(ui, |ui| {
                        if let Some(choice) = mute_choices(ui) {
                            out.mutes.push(MuteRequest {
                                conv: conv.as_str().to_owned(),
                                choice: Some(choice),
                                exceptions: None,
                            });
                            ui.close();
                        }
                    });
                });
            }
        }
    }
}

/// "Still notify for": what gets through this muted conversation. A 1-1 chat has no mentions.
fn exception_menu(ui: &mut Ui, conv: &ConvId, group: bool, out: &mut MenuOutput) {
    menu::submenu(ui, icons::BELL, t("mute.still_notify"), |ui| {
        ui.set_min_width(220.0);
        menu_body(ui, |ui| {
            let mut wanted = crate::mute::published_exceptions(ui.ctx(), conv.as_str());
            let before = wanted;
            let line = |ui: &mut Ui, on: &mut bool, label: &'static str| {
                let id = egui::Id::unique(("mute-except", conv.as_str(), label));
                if Switch::new(id, *on).show_row(ui, t(label), None).clicked() {
                    *on = !*on;
                }
            };
            if group {
                line(ui, &mut wanted.me, "mute.except_me");
                line(ui, &mut wanted.all, "mute.except_all");
            }
            line(ui, &mut wanted.reminders, "mute.except_reminders");
            if wanted != before {
                out.mutes.push(MuteRequest {
                    conv: conv.as_str().to_owned(),
                    choice: None,
                    exceptions: Some(wanted),
                });
            }
        });
    });
}

/// The four mute durations as buttons. Returns the one clicked. Also the info panel's Mute.
pub fn mute_choices(ui: &mut Ui) -> Option<MuteChoice> {
    let mut picked = None;
    for choice in MuteChoice::ALL {
        if menu::entry(ui, icons::CLOCK, t(choice.label_key())).clicked() {
            picked = Some(choice);
        }
    }
    picked
}

/// A coloured tag glyph, the label marker of rows and menus.
pub fn tag_glyph(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let s = size / 2.0;
    let pts = vec![
        center + vec2(-s, -s * 0.7),
        center + vec2(s * 0.35, -s * 0.7),
        center + vec2(s, 0.0),
        center + vec2(s * 0.35, s * 0.7),
        center + vec2(-s, s * 0.7),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
    painter.circle_filled(
        center + vec2(-s * 0.45, 0.0),
        s * 0.18,
        crate::tokens::overlay::FG,
    );
}

/// The label colour as a [`Color32`]; grey for something that is not `#RRGGBB`.
pub fn label_color(hex: &str) -> Color32 {
    let h = hex.trim_start_matches('#');
    if h.len() == 6
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    }
    Color32::GRAY
}

/// The narrowest and widest a label's entry makes its menu; a longer name is cut short.
const LABEL_WIDTH_MIN: f32 = 170.0;
const LABEL_WIDTH_MAX: f32 = 280.0;

/// One label of a menu: its tag and name, a fill when `marked`, and a tick when `checked`.
pub(crate) fn label_entry(ui: &mut Ui, l: &Label, marked: bool, checked: bool) -> egui::Response {
    let p = theme::palette(ui);
    let height = input_mode::target(ui.ctx(), 24.0);
    // Past the 2 pt egui's menus pad with: the tag and the name move in with the other rows.
    let inset = (ui.spacing().button_padding.x - 2.0).max(0.0);
    // Where the name begins, and the room of the tick after it.
    let name_at = 26.0 + inset;
    let after = size::ICON_SMALL + 2.0 * space::M;
    let mut job = egui::text::LayoutJob::simple_singleline(
        l.display_name().clone(),
        theme::regular(text::BODY),
        p.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(LABEL_WIDTH_MAX - name_at - after);
    let name = ui.painter().layout_job(job);
    let width = (name_at + name.size().x + after).max(LABEL_WIDTH_MIN);
    // As wide as its words; the menu's justified layout then fills it to the widest entry. Not
    // the width available, which made the menu as wide as egui's popups may get.
    let (rect, response) = ui.allocate_at_least(vec2(width, height), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            true,
            marked || checked,
            crate::system_line::sentence(&l.display_name()),
        )
    });
    if response.hovered() || marked {
        ui.painter().rect_filled(rect, radius::SMALL, p.row_hover);
    }
    focus_ring(ui, &response, rect, radius::SMALL, p.primary);
    tag_glyph(
        ui.painter(),
        rect.left_center() + vec2(10.0 + inset, 0.0),
        13.0,
        label_color(&l.color),
    );
    let at = rect.left_center() + vec2(name_at, -name.size().y / 2.0);
    ui.painter().galley(at, name, p.text);
    if checked {
        ui.painter().text(
            rect.right_center() - vec2(space::M, 0.0),
            egui::Align2::RIGHT_CENTER,
            crate::icons::CHECK,
            egui::FontId::proportional(size::ICON_SMALL),
            p.primary,
        );
    }
    response
}

fn folder_submenu(ui: &mut Ui, state: &State, conv: &ConvId, out: &mut MenuOutput) {
    menu::submenu(ui, icons::FOLDER, t("folders.add_to"), |ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            for f in &state.arrangement().folders {
                let chosen = f.rules.chats.contains(conv);
                let icon = if chosen { icons::CHECK } else { icons::FOLDER };
                if menu::entry(ui, icon, &f.name).clicked() {
                    let bulk = Bulk::Folder(f.id, !chosen);
                    out.intents.push(ListIntent::Bulk(bulk, vec![conv.clone()]));
                    ui.close();
                }
            }
        });
    });
}

fn label_submenu(ui: &mut Ui, state: &State, conv: &ConvId, out: &mut MenuOutput) {
    let current = state.label_of(conv).map(|l| l.id);
    menu::submenu(ui, icons::TAG_SIMPLE, t("list.label"), |ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            for l in state.labels() {
                if label_entry(ui, l, false, current == Some(l.id)).clicked() {
                    // Clicking the current label takes it off, as the official menu's check does.
                    let target = (current != Some(l.id)).then_some(l.id);
                    out.intents.push(ListIntent::Assign(conv.clone(), target));
                    ui.close();
                }
            }
            if !state.labels().is_empty() {
                ui.separator();
            }
            if current.is_some() && menu::entry(ui, icons::X, t("list.no_label")).clicked() {
                out.intents.push(ListIntent::Assign(conv.clone(), None));
                ui.close();
            }
            if menu::entry(ui, icons::PENCIL_SIMPLE, t("list.manage_labels")).clicked() {
                out.manage_labels = true;
                ui.close();
            }
        });
    });
}

/// "Delete conversation?" Returns the conversation once confirmed.
pub fn delete_dialog(ctx: &Context, state: &State, pending: &mut Option<ConvId>) -> Option<ConvId> {
    let conv = pending.clone()?;
    let name = state.conversation(&conv).map_or("", |c| c.name.as_str());
    let (choice, ()) = ConfirmDialog::new("chat-delete", t("list.delete"), t("list.delete"))
        .danger()
        .width(380.0)
        .show(ctx, |ui| {
            ui.label(RichText::new(name).strong());
            ui.label(t("list.delete_body"));
        });
    match choice {
        Some(Choice::Confirm) => {
            *pending = None;
            Some(conv)
        }
        Some(Choice::Cancel) => {
            *pending = None;
            None
        }
        None => None,
    }
}

/// The label manager: list, rename, recolour, delete, create.
#[derive(Default)]
pub struct LabelManager {
    open: bool,
    new_text: String,
    new_color: usize,
    /// The label being edited: its id and the draft name.
    editing: Option<(i64, String)>,
}

impl LabelManager {
    pub fn open(&mut self) {
        self.open = true;
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Shows the dialog when open and returns what the user asked for this frame.
    pub fn show(&mut self, ctx: &Context, state: &State) -> Vec<ListIntent> {
        let mut intents = Vec::new();
        if !self.open {
            return intents;
        }
        let ((), closed) = modal::show(
            ctx,
            "chat-labels",
            t("list.labels_title"),
            400.0,
            true,
            |ui| {
                dialog::body(ui, |ui| {
                    if state.labels().is_empty() {
                        crate::components::note::muted(ui, t("list.no_labels"));
                    }
                    for l in state.labels() {
                        self.label_row(ui, l, &mut intents);
                    }
                    ui.add_space(space::M);
                    ui.separator();
                    ui.add_space(space::XS);
                    self.new_label_row(ui, &mut intents);
                });
            },
        );
        if closed {
            self.open = false;
            self.editing = None;
        }
        intents
    }

    /// The colour, the name field and "Add".
    fn new_label_row(&mut self, ui: &mut Ui, intents: &mut Vec<ListIntent>) {
        ui.horizontal(|ui| {
            let color = LABEL_COLORS[self.new_color % LABEL_COLORS.len()];
            color_dot(ui, color, &mut self.new_color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = Button::secondary(t("common.add")).show(ui).clicked();
                let edit = TextField::new("chat-label-new", &mut self.new_text)
                    .hint(t("list.new_label"))
                    .show(ui);
                let enter = crate::components::text_field::entered(ui, &edit);
                if (add || enter) && !self.new_text.trim().is_empty() {
                    intents.push(ListIntent::CreateLabel {
                        text: std::mem::take(&mut self.new_text),
                        color: color.to_owned(),
                    });
                }
            });
        });
    }

    fn label_row(&mut self, ui: &mut Ui, l: &Label, intents: &mut Vec<ListIntent>) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
            tag_glyph(ui.painter(), rect.center(), 14.0, label_color(&l.color));
            let mut saved = false;
            if let Some((id, draft)) = self.editing.as_mut().filter(|(id, _)| *id == l.id) {
                let id = *id;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = Button::secondary(t("common.save")).show(ui).clicked();
                    // A colour dot cycles through the presets.
                    let at = LABEL_COLORS
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case(&l.color))
                        .unwrap_or(0);
                    let mut next = at;
                    color_dot(ui, &l.color, &mut next);
                    TextField::new("chat-label-edit", draft)
                        .name(t("a11y.label_name"))
                        .show(ui);
                    if next != at {
                        intents.push(ListIntent::EditLabel {
                            id,
                            text: l.display_name(),
                            color: LABEL_COLORS[next % LABEL_COLORS.len()].to_owned(),
                        });
                    }
                    if save {
                        intents.push(ListIntent::EditLabel {
                            id,
                            text: draft.clone(),
                            color: l.color.clone(),
                        });
                        saved = true;
                    }
                });
                if saved {
                    self.editing = None;
                }
            } else {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Button::danger(t("common.delete")).show(ui).clicked() {
                        intents.push(ListIntent::DeleteLabel(l.id));
                    }
                    if Button::text(t("list.rename")).show(ui).clicked() {
                        self.editing = Some((l.id, l.display_name()));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(crate::system_line::sentence(&l.display_name()))
                                .truncate(),
                        );
                    });
                });
            }
        });
    }
}

/// A round colour swatch; clicking it picks the next preset into `index`.
fn color_dot(ui: &mut Ui, hex: &str, index: &mut usize) {
    let side = input_mode::target(ui.ctx(), 20.0);
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("list.label")));
    ui.painter()
        .circle_filled(rect.center(), 8.0, label_color(hex));
    let ring = theme::palette(ui).primary;
    focus_ring(ui, &response, rect, radius::SMALL, ring);
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *index = (*index + 1) % LABEL_COLORS.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, ListEvent, Preview, UserId,
    };

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut a = Conversation::new(
            ConvId::new("a"),
            ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            "An",
        );
        a.last_message = Some(Preview {
            sender: UserId::new("a"),
            text: "hi".into(),
            ts: Timestamp(5),
        });
        a.last_activity = Timestamp(5);
        let empty = Conversation::new(
            ConvId::new("e"),
            ConversationKind::Direct {
                peer: UserId::new("e"),
            },
            "Empty",
        );
        let mut g = Conversation::new(
            ConvId::new("g1"),
            ConversationKind::Group { member_count: 3 },
            "Group",
        );
        g.last_message = a.last_message.clone();
        g.last_activity = Timestamp(4);
        s.apply(ClientEvent::ConversationsLoaded(vec![a, empty, g]));
        s
    }

    fn labels(item: &[MenuItem]) -> Vec<&'static str> {
        item.iter()
            .filter_map(|i| match i {
                MenuItem::Action { label, .. } => Some(*label),
                MenuItem::ConfirmDelete(_) => Some(t("list.delete")),
                MenuItem::LeaveGroup(_) => Some(t("gadmin.row_leave")),
                MenuItem::Labels => Some(t("list.label")),
                MenuItem::Mute { muted: false } => Some(t("mute.mute")),
                MenuItem::Mute { muted: true } => Some(t("mute.turn_on")),
                MenuItem::Extra(extra) => Some(t(extra.label_key())),
                MenuItem::Snooze(_) => Some(t("snooze.menu")),
                MenuItem::Folders => Some(t("folders.add_to")),
                MenuItem::Separator => None,
            })
            .collect()
    }

    #[test]
    fn menu_follows_the_conversation() {
        let mut s = state();
        let a = ConvId::new("a");
        assert_eq!(
            labels(&menu_items(&s, &a, false)),
            [
                t("list.pin"),
                t("list.label"),
                t("list.mark_unread"),
                t("row.nickname"),
                t("row.add_to_group"),
                t("mute.mute"),
                t("list.move_other"),
                t("list.archive"),
                t("snooze.menu"),
                t("list.hide"),
                t("list.delete"),
                t("row.unfriend"),
                t("row.report")
            ]
        );
        s.pin_conversation(&a, true, Timestamp(9));
        s.mark_unread(&a, true);
        s.archive_conversation(&a, true);
        let l = labels(&menu_items(&s, &a, true));
        assert_eq!(l[0], t("list.unpin"));
        assert!(l.contains(&t("list.mark_read")) && l.contains(&t("list.move_focused")));
        assert!(l.contains(&t("mute.turn_on")) && !l.contains(&t("mute.mute")));
        // Nothing to pin or delete in a conversation with no message.
        assert_eq!(
            labels(&menu_items(&s, &ConvId::new("e"), false)),
            [
                t("list.label"),
                t("list.mark_unread"),
                t("row.nickname"),
                t("row.add_to_group"),
                t("mute.mute"),
                t("list.move_other"),
                t("list.archive"),
                t("snooze.menu"),
                t("list.hide"),
                t("row.unfriend"),
                t("row.report")
            ]
        );
        // A group: no nickname, add to group or unfriend; Leave group sits with Report at the end.
        assert_eq!(
            labels(&menu_items(&s, &ConvId::new("g1"), false)),
            [
                t("list.pin"),
                t("list.label"),
                t("list.mark_unread"),
                t("mute.mute"),
                t("list.move_other"),
                t("list.archive"),
                t("snooze.menu"),
                t("list.hide"),
                t("list.delete"),
                t("gadmin.row_leave"),
                t("row.report")
            ]
        );
        assert!(menu_items(&s, &ConvId::new("nope"), false).is_empty());
    }

    #[test]
    fn intents_reach_the_model() {
        let mut s = state();
        let a = ConvId::new("a");
        s.apply(ClientEvent::List(ListEvent::LabelsLoaded {
            labels: vec![Label {
                id: 4,
                text: "Work".into(),
                ..Label::default()
            }],
            version: 1,
        }));
        assert!(apply(&mut s, ListIntent::Pin(a.clone(), true), Timestamp(1)).is_some());
        assert!(s.conversation(&a).unwrap().is_pinned());
        assert!(apply(&mut s, ListIntent::Assign(a.clone(), Some(4)), Timestamp(1)).is_some());
        assert_eq!(s.label_of(&a).unwrap().id, 4);
        let made = ListIntent::CreateLabel {
            text: "New".into(),
            color: "#0068FF".into(),
        };
        assert!(apply(&mut s, made, Timestamp(1)).is_some());
        assert_eq!(s.labels().len(), 2);
        assert!(apply(&mut s, ListIntent::DeleteLabel(4), Timestamp(1)).is_some());
        assert!(s.label_of(&a).is_none());
    }

    #[test]
    fn colours_parse() {
        assert_eq!(label_color("#0068FF"), Color32::from_rgb(0, 0x68, 0xff));
        assert_eq!(label_color("nope"), Color32::GRAY);
    }

    #[test]
    fn dialogs_draw_headless() {
        let mut s = state();
        s.apply(ClientEvent::List(ListEvent::LabelsLoaded {
            labels: vec![Label {
                id: 4,
                text: "Công việc".into(),
                color: "#E55039".into(),
                ..Label::default()
            }],
            version: 1,
        }));
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut manager = LabelManager::default();
        manager.open();
        let mut pending = Some(ConvId::new("a"));
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(manager.show(ui.ctx(), &s).is_empty());
                assert_eq!(delete_dialog(ui.ctx(), &s, &mut pending), None);
            });
            out.textures_delta.clear();
        }
        assert!(manager.is_open() && pending.is_some());
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn deleting_a_chat_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut pending = Some(zalor_model::ConvId::new("g:1"));
        fits_a_finger("chat-delete", |ui| {
            delete_dialog(ui.ctx(), core.state(), &mut pending);
        });
    }

    #[test]
    fn the_labels_fit() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut manager = LabelManager {
            open: true,
            ..LabelManager::default()
        };
        fits_a_finger("chat-labels", |ui| {
            manager.show(ui.ctx(), core.state());
        });
    }
}
