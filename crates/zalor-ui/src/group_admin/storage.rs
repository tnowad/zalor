//! The storage view: every photo and video, file and link of a conversation's loaded messages,
//! by day, with filters by sender and date, and open and save.
//!
//! The official client builds this view from its local message database, not from a server
//! call (`docs/re/group-admin.md` §8), so zalor does the same with the messages it has.

use std::collections::HashSet;

use chrono::NaiveDate;
use egui::{Align2, Context, CornerRadius, Pos2, Rect, RichText, Sense, Ui, Vec2, vec2};
use zalor_model::group_admin::Action;
use zalor_model::{
    AttachmentKind, Command, ConvId, Message, MessageBody, MessageWindow, State, Timestamp, UserId,
};

use super::Out;
use super::glyphs;
use crate::i18n::{t, tf};
use crate::message_log::{find_links, human_size, link_url};
use crate::{avatar, icons, media, modal, theme, time_fmt};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Media,
    Files,
    Links,
    Voices,
}

impl Tab {
    pub const ALL: [Self; 4] = [Self::Media, Self::Files, Self::Links, Self::Voices];

    fn label(self) -> &'static str {
        match self {
            Self::Media => t("info.photos_videos"),
            Self::Files => t("info.files"),
            Self::Links => t("info.links"),
            Self::Voices => t("info.voices"),
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Media => t("info.no_photos"),
            Self::Files => t("info.no_files"),
            Self::Links => t("info.no_links"),
            Self::Voices => t("info.no_voices"),
        }
    }
}

/// How far back the date filter looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Any,
    Days7,
    Days30,
    Days90,
}

impl Range {
    pub const ALL: [Self; 4] = [Self::Any, Self::Days7, Self::Days30, Self::Days90];

    fn label(self) -> &'static str {
        match self {
            Self::Any => t("gadmin.range_any"),
            Self::Days7 => t("gadmin.range_7"),
            Self::Days30 => t("gadmin.range_30"),
            Self::Days90 => t("gadmin.range_90"),
        }
    }

    /// The oldest time that passes, `None` for everything.
    pub fn since(self, now: Timestamp) -> Option<Timestamp> {
        let days: i64 = match self {
            Self::Any => return None,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
        };
        Some(Timestamp(now.millis() - days * 24 * 60 * 60 * 1000))
    }
}

/// One shared item.
#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    /// The message's row in the window, to delete it by.
    pub uid: u64,
    pub tab: Tab,
    pub ts: Timestamp,
    pub sender: UserId,
    /// A file's or picture's name; a link's address.
    pub name: String,
    pub size: u64,
    /// What opens or saves: the file, the picture, the link.
    pub url: Option<String>,
    /// A picture to show as the tile.
    pub thumb: Option<String>,
    pub video: bool,
}

zalo_redact::redacted_debug!(struct Item { uid, ts, sender, size, video });

/// The shared items of `messages`, newest first: pictures and videos, files and voice
/// messages, links (once each, at their newest message).
pub fn collect<'a>(messages: impl DoubleEndedIterator<Item = &'a Message>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for m in messages.rev() {
        let mut item = |tab, name: String, size, url: Option<String>, thumb, video| {
            items.push(Item {
                uid: m.uid,
                tab,
                ts: m.ts,
                sender: m.sender.clone(),
                name,
                size,
                url,
                thumb,
                video,
            });
        };
        match &m.body {
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => item(
                    Tab::Media,
                    a.name.clone(),
                    a.size,
                    a.viewer_url().or(a.url.as_deref()).map(str::to_owned),
                    a.preview_url().map(str::to_owned),
                    false,
                ),
                AttachmentKind::Video { .. } => item(
                    Tab::Media,
                    a.name.clone(),
                    a.size,
                    a.url.clone(),
                    a.preview_url().map(str::to_owned),
                    true,
                ),
                AttachmentKind::File => {
                    item(
                        Tab::Files,
                        a.name.clone(),
                        a.size,
                        a.url.clone(),
                        None,
                        false,
                    );
                }
                AttachmentKind::Voice => {
                    item(
                        Tab::Voices,
                        a.name.clone(),
                        a.size,
                        a.url.clone(),
                        None,
                        false,
                    );
                }
            },
            MessageBody::Link(l) => {
                if seen.insert(l.url.clone()) {
                    item(
                        Tab::Links,
                        l.url.clone(),
                        0,
                        Some(l.url.clone()),
                        None,
                        false,
                    );
                }
            }
            MessageBody::Text(text) | MessageBody::RichText(zalor_model::RichText { text, .. }) => {
                for range in find_links(text) {
                    let url = link_url(&text[range]);
                    if seen.insert(url.clone()) {
                        item(Tab::Links, url.clone(), 0, Some(url), None, false);
                    }
                }
            }
            _ => {}
        }
    }
    items
}

/// The items of `tab` that pass the filters.
pub fn filtered<'a>(
    items: &'a [Item],
    tab: Tab,
    sender: Option<&UserId>,
    range: Range,
    now: Timestamp,
) -> Vec<&'a Item> {
    let since = range.since(now);
    items
        .iter()
        .filter(|i| i.tab == tab)
        .filter(|i| sender.is_none_or(|s| &i.sender == s))
        .filter(|i| since.is_none_or(|s| i.ts >= s))
        .collect()
}

/// The people who sent items, in order of first appearance (newest first).
pub fn senders(items: &[Item], tab: Tab) -> Vec<UserId> {
    let mut out: Vec<UserId> = Vec::new();
    for i in items.iter().filter(|i| i.tab == tab) {
        if !out.contains(&i.sender) {
            out.push(i.sender.clone());
        }
    }
    out
}

/// Consecutive items of one local day, newest day first.
pub fn by_day<'a>(items: &[&'a Item]) -> Vec<(Option<NaiveDate>, Vec<&'a Item>)> {
    let mut days: Vec<(Option<NaiveDate>, Vec<&Item>)> = Vec::new();
    for item in items {
        let day = time_fmt::local_date(item.ts);
        match days.last_mut() {
            Some((d, list)) if *d == day => list.push(item),
            _ => days.push((day, vec![item])),
        }
    }
    days
}

/// The open storage view.
pub struct StorageView {
    pub conv: ConvId,
    pub tab: Tab,
    pub sender: Option<UserId>,
    pub range: Range,
    /// The items for the conversation and window revision they were built from.
    cache: Option<(u64, Vec<Item>)>,
}

const TILE: f32 = 104.0;

impl StorageView {
    pub fn new(conv: ConvId, tab: Tab) -> Self {
        Self {
            conv,
            tab,
            sender: None,
            range: Range::Any,
            cache: None,
        }
    }

    fn items(&mut self, state: &State) -> &[Item] {
        let window = state.messages(&self.conv);
        let rev = window.map_or(0, MessageWindow::rev);
        if self.cache.as_ref().is_none_or(|(r, _)| *r != rev) {
            let items = window.map_or_else(Vec::new, |w| collect(w.iter()));
            self.cache = Some((rev, items));
        }
        self.cache.as_ref().map_or(&[], |(_, i)| i.as_slice())
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show(
            ctx,
            "group-admin-storage",
            t("gadmin.storage_title"),
            720.0,
            true,
            |ui| {
                self.body(ui, state, &mut out);
            },
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, out: &mut Out) {
        let p = theme::palette(ui);
        let (tab, range) = (self.tab, self.range);
        let items = self.items(state).to_vec();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            for t in Tab::ALL {
                let n = items.iter().filter(|i| i.tab == t).count();
                let label = format!("{} ({n})", t.label());
                if ui.selectable_label(self.tab == t, label).clicked() {
                    self.tab = t;
                    // The sender may not have sent anything of this kind.
                    self.sender = None;
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new(glyphs::FUNNEL).color(p.text_secondary));
            let who = self.sender.as_ref().map_or_else(
                || t("gadmin.all_senders").to_owned(),
                |u| state.display_name(u).to_owned(),
            );
            egui::ComboBox::from_id_salt("group-admin-storage-sender")
                .selected_text(who)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.sender, None, t("gadmin.all_senders"));
                    let all = state.may(&self.conv, Action::ViewMembers);
                    for u in senders(&items, tab)
                        .into_iter()
                        .filter(|u| all || state.role_of(&self.conv, u).is_admin())
                    {
                        let name = state.display_name(&u).to_owned();
                        ui.selectable_value(&mut self.sender, Some(u), name);
                    }
                });
            egui::ComboBox::from_id_salt("group-admin-storage-range")
                .selected_text(range.label())
                .show_ui(ui, |ui| {
                    for r in Range::ALL {
                        ui.selectable_value(&mut self.range, r, r.label());
                    }
                });
        });
        let now = time_fmt::now();
        let shown = filtered(&items, self.tab, self.sender.as_ref(), self.range, now);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(
                RichText::new(tf(
                    "gadmin.storage_count",
                    &[("n", &shown.len().to_string())],
                ))
                .color(p.text_secondary),
            );
        });
        ui.separator();
        if shown.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| ui.weak(self.tab.empty()));
            self.older(ui, state, out);
            ui.add_space(24.0);
            return;
        }
        let today = time_fmt::local_date(now);
        for (day, list) in by_day(&shown) {
            let label = match (day, today) {
                (Some(d), Some(t)) => time_fmt::day_label(d, t),
                _ => String::new(),
            };
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(
                    RichText::new(label)
                        .font(theme::semibold(13.0))
                        .color(p.text_secondary),
                );
            });
            match self.tab {
                Tab::Media => media_grid(ui, state, &self.conv, &list, out),
                Tab::Files | Tab::Voices => {
                    for item in list {
                        file_row(ui, state, &self.conv, item, out);
                    }
                }
                Tab::Links => {
                    for item in list {
                        link_row(ui, state, &self.conv, item, out);
                    }
                }
            }
        }
        self.older(ui, state, out);
        ui.add_space(12.0);
    }

    /// The view covers what is loaded: a way to load further back.
    fn older(&self, ui: &mut Ui, state: &State, out: &mut Out) {
        let Some(window) = state.messages(&self.conv) else {
            return;
        };
        if !window.has_older() {
            return;
        }
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            if window.is_loading_older() {
                ui.spinner();
            } else if ui.button(t("gadmin.load_older")).clicked() {
                out.older = Some(self.conv.clone());
            }
        });
    }
}

/// "Delete for me", as the PC's storage view deletes the message behind an item.
fn delete_entry(ui: &mut Ui, conv: &ConvId, item: &Item, out: &mut Out) {
    if ui.button(t("gadmin.delete_for_me")).clicked() {
        out.delete.push((conv.clone(), item.uid));
        ui.close();
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // a handful of tiles per row; the count is at least 1
fn media_grid(ui: &mut Ui, state: &State, conv: &ConvId, items: &[&Item], out: &mut Out) {
    let p = theme::palette(ui);
    let gap = 6.0;
    let per_row = (((ui.available_width() - 32.0) + gap) / (TILE + gap))
        .floor()
        .max(1.0) as usize;
    for (r, chunk) in items.chunks(per_row).enumerate() {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), TILE + gap), Sense::hover());
        for (c, item) in chunk.iter().enumerate() {
            let tile = Rect::from_min_size(
                Pos2::new(rect.min.x + 16.0 + c as f32 * (TILE + gap), rect.min.y),
                Vec2::splat(TILE),
            );
            let texture = item
                .thumb
                .as_deref()
                .and_then(|u| media::texture(ui, state, u))
                .filter(|_| !item.video);
            if let Some(texture) = texture {
                egui::Image::new(&texture)
                    .uv(avatar::square_uv(texture.size_vec2()))
                    .corner_radius(6.0)
                    .paint_at(ui, tile);
            } else {
                ui.painter()
                    .rect_filled(tile, CornerRadius::same(6), p.input_bg);
                ui.painter().text(
                    tile.center(),
                    Align2::CENTER_CENTER,
                    if item.video {
                        icons::PLAY
                    } else {
                        icons::IMAGE
                    },
                    egui::FontId::proportional(26.0),
                    p.text_secondary,
                );
            }
            let response = ui
                .interact(
                    tile,
                    ui.scope_id().with(("storage-media", r, c)),
                    Sense::click(),
                )
                .on_hover_text(format!(
                    "{} · {}",
                    state.display_name(&item.sender),
                    item.name
                ));
            if state.sharing_blocked(conv) {
                response.context_menu(|ui| delete_entry(ui, conv, item, out));
            } else if let Some(url) = &item.url {
                if response
                    .clone()
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                response.context_menu(|ui| {
                    if ui.button(t("gadmin.open")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        ui.close();
                    }
                    if ui.button(t("gadmin.save")).clicked() {
                        out.raw.push(Command::SaveFile {
                            url: url.clone(),
                            name: file_name(item),
                        });
                        ui.close();
                    }
                    delete_entry(ui, conv, item, out);
                });
            }
        }
    }
}

/// The name a saved item gets.
fn file_name(item: &Item) -> String {
    if item.name.trim().is_empty() {
        item.url
            .as_deref()
            .and_then(|u| u.rsplit('/').next())
            .unwrap_or("file")
            .split('?')
            .next()
            .unwrap_or("file")
            .to_owned()
    } else {
        item.name.clone()
    }
}

fn file_row(ui: &mut Ui, state: &State, conv: &ConvId, item: &Item, out: &mut Out) {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    response.context_menu(|ui| delete_entry(ui, conv, item, out));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.row_hover);
    }
    ui.painter().text(
        Pos2::new(rect.min.x + 30.0, rect.center().y),
        Align2::CENTER_CENTER,
        icons::FILE,
        egui::FontId::proportional(22.0),
        p.text_secondary,
    );
    let mut name =
        egui::text::LayoutJob::simple_singleline(file_name(item), theme::regular(14.0), p.text);
    name.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 230.0);
    let galley = ui.painter().layout_job(name);
    ui.painter().galley(
        Pos2::new(rect.min.x + 52.0, rect.center().y - 15.0),
        galley,
        egui::Color32::PLACEHOLDER,
    );
    let detail = format!(
        "{} · {}",
        human_size(item.size),
        state.display_name(&item.sender)
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 52.0, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        detail,
        theme::regular(12.0),
        p.text_secondary,
    );
    let Some(url) = &item.url else {
        return;
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 8.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    if child.button(t("gadmin.save")).clicked() {
        out.raw.push(Command::SaveFile {
            url: url.clone(),
            name: file_name(item),
        });
    }
    if child.button(t("gadmin.open")).clicked() {
        out.open_file = Some((url.clone(), file_name(item)));
    }
}

fn link_row(ui: &mut Ui, state: &State, conv: &ConvId, item: &Item, out: &mut Out) {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.row_hover);
    }
    ui.painter().text(
        Pos2::new(rect.min.x + 30.0, rect.center().y),
        Align2::CENTER_CENTER,
        icons::LINK,
        egui::FontId::proportional(20.0),
        p.text_secondary,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        item.name.clone(),
        theme::regular(14.0),
        p.primary,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 120.0);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 52.0, rect.center().y - 15.0),
        galley,
        egui::Color32::PLACEHOLDER,
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 52.0, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        state.display_name(&item.sender),
        theme::regular(12.0),
        p.text_secondary,
    );
    let Some(url) = &item.url else {
        return;
    };
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    response.context_menu(|ui| {
        if ui.button(t("gadmin.open")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            ui.close();
        }
        if !state.sharing_blocked(conv) && ui.button(t("gadmin.copy_link")).clicked() {
            ui.ctx().copy_text(url.clone());
            ui.close();
        }
        delete_entry(ui, conv, item, out);
    });
}
