//! "Send from My Documents" (Android's quick picker): tick messages of the My Cloud chat and
//! send them to the conversation that is open. Sending is a forward, so it works and fails as
//! forwarding does (only texts can enter an encrypted chat).

use crate::components::scroll::finger_scroll;
use std::collections::BTreeSet;

use egui::{Context, RichText, ScrollArea};
use zalor_model::my_docs::{self, DocItem, DocKind, DocSort, MAX_SEND, TypeFilter};
use zalor_model::{ConvId, MsgId, State};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::text_field::TextField;
use crate::components::{dialog, touch_rows};
use crate::i18n::{t, tf};
use crate::tokens::{size, space};
use crate::{input_mode, modal, theme};

/// What the picker asks for.
pub enum PickOutcome {
    Open,
    Cancel,
    Send(Vec<MsgId>),
}

#[derive(Default)]
pub struct MyDocsPicker {
    query: String,
    filter: TypeFilter,
    selected: BTreeSet<MsgId>,
    /// How many messages were loaded when history was last asked for.
    asked_at: Option<usize>,
}

zalo_redact::redacted_debug!(struct MyDocsPicker { asked_at });

pub(crate) fn filter_key(filter: TypeFilter) -> &'static str {
    match filter {
        TypeFilter::All => "docs.type_all",
        TypeFilter::PhotoVideo => "docs.type_photo_video",
        TypeFilter::Audio => "docs.type_audio",
        TypeFilter::Text => "docs.texts",
        TypeFilter::Link => "docs.links",
        TypeFilter::Pdf => "docs.type_pdf",
        TypeFilter::Document => "docs.type_document",
        TypeFilter::Spreadsheet => "docs.type_spreadsheet",
        TypeFilter::Presentation => "docs.type_presentation",
        TypeFilter::Archive => "docs.type_archive",
    }
}

/// The widest the type filter gets.
const FILTER_WIDTH: f32 = 160.0;

/// The type filter and the search box, shared by the picker and the page.
pub(crate) fn search_row(
    ui: &mut egui::Ui,
    id: &str,
    filter: &mut TypeFilter,
    query: &mut String,
) -> bool {
    let mut changed = false;
    let height = input_mode::target(ui.ctx(), size::CONTROL);
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let filter_width = FILTER_WIDTH.min(ui.available_width() / 2.0);
        let width = (ui.available_width() - filter_width - gap).min(260.0);
        ui.allocate_ui(egui::vec2(width, height), |ui| {
            changed |= TextField::search(id, query)
                .hint(t("docs.search"))
                .show(ui)
                .changed();
        });
        let options = TypeFilter::ALL.map(|f| (f, t(filter_key(f))));
        changed |= Dropdown::new(id, t("docs.by_type"))
            .width(filter_width)
            .show(ui, &options, filter);
    });
    changed
}

fn label(item: &DocItem) -> String {
    let name = item.name.trim();
    match item.kind {
        DocKind::Photo => t("docs.photo_name").to_owned(),
        DocKind::Voice => t("docs.voice_name").to_owned(),
        DocKind::Video if name.is_empty() => t("docs.video_name").to_owned(),
        _ => name.to_owned(),
    }
}

impl MyDocsPicker {
    /// Whether more of the My Cloud history should be loaded: the list holds only what is.
    pub fn wants_history(&mut self, state: &State) -> Option<ConvId> {
        let cloud = my_docs::cloud_conv(state)?;
        let loaded = my_docs::loaded(state);
        let more = state.messages(&cloud).is_none() || my_docs::has_older(state);
        if more && self.asked_at != Some(loaded) {
            self.asked_at = Some(loaded);
            return Some(cloud);
        }
        None
    }

    pub fn show(&mut self, ctx: &Context, state: &State) -> PickOutcome {
        let mut items = my_docs::items(state, None, DocSort::TimeDesc);
        my_docs::narrow(&mut items, self.filter, &self.query);
        let mut outcome = PickOutcome::Open;
        let ((), closed) = modal::show(
            ctx,
            "my-docs-picker",
            t("docs.picker_title"),
            460.0,
            true,
            |ui| {
                let p = theme::palette(ui);
                dialog::body(ui, |ui| {
                    search_row(ui, "picker-type", &mut self.filter, &mut self.query);
                    ui.add_space(space::M);
                    if items.is_empty() {
                        EmptyState::new(t("docs.empty")).show(ui);
                    }
                    let row = input_mode::target(ui.ctx(), 22.0);
                    let room = ui.ctx().content_rect().height() - 240.0;
                    let scrolled = ScrollArea::vertical()
                        .max_height(room.clamp(2.0 * row, 320.0))
                        .show_rows(ui, row, items.len(), |ui, rows| {
                            touch_rows(ui);
                            for item in &items[rows] {
                                self.row(ui, item, row);
                            }
                        });
                    finger_scroll(ui, &scrolled);
                    ui.add_space(space::M);
                    ui.horizontal_wrapped(|ui| {
                        let n = self.selected.len();
                        let send = tf("docs.picker_send", &[("count", &n.to_string())]);
                        if Button::primary(&send).enabled(n > 0).show(ui).clicked() {
                            outcome = PickOutcome::Send(self.selected.iter().cloned().collect());
                        }
                        if Button::secondary(t("docs.cancel")).show(ui).clicked() {
                            outcome = PickOutcome::Cancel;
                        }
                        if n >= MAX_SEND {
                            let limit = tf("docs.picker_max", &[("max", &MAX_SEND.to_string())]);
                            ui.label(RichText::new(limit).color(p.text_secondary));
                        }
                    });
                });
            },
        );
        if closed {
            return PickOutcome::Cancel;
        }
        outcome
    }

    fn row(&mut self, ui: &mut egui::Ui, item: &DocItem, height: f32) {
        let ticked = self.selected.contains(&item.server_id);
        let enabled = ticked || self.selected.len() < MAX_SEND;
        let size = if item.size > 0 {
            format!(" · {}", crate::message_log::human_size(item.size))
        } else {
            String::new()
        };
        let text = format!("{}{size}", label(item));
        // One line each: the list skips rows by their height.
        let width = ui.available_width();
        ui.allocate_ui(egui::vec2(width, height), |ui| {
            ui.horizontal(|ui| {
                let id = ui.scope_id().with(&item.server_id);
                let clicked = Checkbox::new(id, ticked, &text)
                    .enabled(enabled)
                    .hide_label()
                    .show(ui)
                    .clicked();
                let name = ui.add(
                    egui::Label::new(&text)
                        .truncate()
                        .selectable(false)
                        // Not a tab stop of its own: the box is.
                        .sense(egui::Sense::CLICK),
                );
                if clicked || (enabled && name.clicked()) {
                    if ticked {
                        self.selected.remove(&item.server_id);
                    } else {
                        self.selected.insert(item.server_id.clone());
                    }
                }
            });
        });
    }
}
