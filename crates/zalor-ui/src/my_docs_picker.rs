//! "Send from My Documents" (Android's quick picker): tick messages of the My Cloud chat and
//! send them to the conversation that is open. Sending is a forward, so it works and fails as
//! forwarding does (only texts can enter an encrypted chat).

use std::collections::BTreeSet;

use egui::{Context, RichText, ScrollArea, TextEdit};
use zalor_model::my_docs::{self, DocItem, DocKind, DocSort, MAX_SEND, TypeFilter};
use zalor_model::{ConvId, MsgId, State};

use crate::i18n::{t, tf};
use crate::{modal, theme};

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

/// The type filter and the search box, shared by the picker and the page.
pub(crate) fn search_row(
    ui: &mut egui::Ui,
    id: &str,
    filter: &mut TypeFilter,
    query: &mut String,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let field = ui.add(
            TextEdit::singleline(query)
                .hint_text(t("docs.search"))
                .desired_width(220.0),
        );
        crate::keyboard::set(&field, crate::keyboard::Kind::Search);
        changed |= field.changed();
        egui::ComboBox::from_id_salt(id)
            .selected_text(t(filter_key(*filter)))
            .show_ui(ui, |ui| {
                for f in TypeFilter::ALL {
                    changed |= ui.selectable_value(filter, f, t(filter_key(f))).changed();
                }
            });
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
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    search_row(ui, "picker-type", &mut self.filter, &mut self.query);
                    ui.add_space(8.0);
                    if items.is_empty() {
                        ui.label(RichText::new(t("docs.empty")).color(p.text_secondary));
                    }
                    ScrollArea::vertical().max_height(320.0).show_rows(
                        ui,
                        22.0,
                        items.len(),
                        |ui, rows| {
                            for item in &items[rows] {
                                self.row(ui, item);
                            }
                        },
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let n = self.selected.len();
                        let send = tf("docs.picker_send", &[("count", &n.to_string())]);
                        if ui.add_enabled(n > 0, egui::Button::new(send)).clicked() {
                            outcome = PickOutcome::Send(self.selected.iter().cloned().collect());
                        }
                        if ui.button(t("docs.cancel")).clicked() {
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

    fn row(&mut self, ui: &mut egui::Ui, item: &DocItem) {
        let mut ticked = self.selected.contains(&item.server_id);
        let enabled = ticked || self.selected.len() < MAX_SEND;
        ui.horizontal(|ui| {
            let size = if item.size > 0 {
                format!(" · {}", crate::message_log::human_size(item.size))
            } else {
                String::new()
            };
            let text = format!("{}{size}", label(item));
            if ui
                .add_enabled(enabled, egui::Checkbox::new(&mut ticked, text))
                .changed()
            {
                if ticked {
                    self.selected.insert(item.server_id.clone());
                } else {
                    self.selected.remove(&item.server_id);
                }
            }
        });
    }
}
