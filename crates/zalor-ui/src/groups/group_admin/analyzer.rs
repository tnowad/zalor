//! The "Community analyzer" dialog: the week's figures and two line charts, as in Zalo PC.

use crate::components::scroll::finger_scroll;
use crate::tokens::{space, text};
use egui::{Color32, Context, Pos2, RichText, ScrollArea, Sense, Stroke, Ui, vec2};
use zalor_model::group_stats::{DayStats, Figure, summarize};
use zalor_model::{ConvId, State};

use super::{Out, error_line};
use crate::components::empty_state::EmptyState;
use crate::components::loading;
use crate::i18n::t;
use crate::{modal, theme};

pub struct AnalyzerDialog {
    pub conv: ConvId,
}

impl AnalyzerDialog {
    pub fn new(conv: ConvId) -> Self {
        Self { conv }
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        let ((), closed) = modal::show(
            ctx,
            "group-admin-analyzer",
            t("gadmin.analyzer"),
            560.0,
            true,
            |ui| self.body(ui, state, error),
        );
        out.close |= closed;
        out
    }

    fn body(&self, ui: &mut Ui, state: &State, error: Option<&str>) {
        ui.add_space(space::L);
        error_line(ui, error);
        let days = state
            .group_admin()
            .info(&self.conv)
            .and_then(|i| i.stats.as_deref());
        let Some(days) = days else {
            if error.is_none() {
                loading::show(ui, Some(t("common.loading")));
            }
            ui.add_space(space::L);
            return;
        };
        if days.is_empty() {
            EmptyState::new(t("gadmin.stats_none")).show(ui);
            ui.add_space(space::L);
            return;
        }
        let scrolled = ScrollArea::vertical()
            .id_salt("group-admin-analyzer-body")
            .show(ui, |ui| {
                let s = summarize(days);
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(space::XL);
                    card(ui, t("gadmin.stats_left"), s.left, true);
                    card(ui, t("gadmin.stats_new"), s.new, false);
                    card(ui, t("gadmin.stats_per_user"), s.messages_per_user, false);
                    card(ui, t("gadmin.stats_active"), s.active, false);
                    card(ui, t("gadmin.stats_messages"), s.messages, false);
                });
                let p = theme::palette(ui);
                chart(
                    ui,
                    days,
                    &[
                        (t("gadmin.stats_messages"), p.primary, |d| d.total),
                        (t("gadmin.stats_text"), p.text_secondary, |d| d.text),
                        (
                            t("gadmin.stats_photo"),
                            Color32::from_rgb(60, 186, 159),
                            |d| d.photo,
                        ),
                        (
                            t("gadmin.stats_sticker"),
                            Color32::from_rgb(232, 165, 60),
                            |d| d.sticker,
                        ),
                        (t("gadmin.stats_file"), p.error, |d| d.file),
                    ],
                );
                chart(
                    ui,
                    days,
                    &[
                        (
                            t("gadmin.stats_active"),
                            Color32::from_rgb(16, 150, 24),
                            |d| d.active_users,
                        ),
                        (t("gadmin.stats_new"), p.primary, |d| d.new_users),
                        (t("gadmin.stats_left"), p.error, |d| d.left_users),
                    ],
                );
                ui.add_space(space::L);
            });
        finger_scroll(ui, &scrolled);
    }
}

/// One figure; `up_is_bad` colours growth red (people leaving).
fn card(ui: &mut Ui, label: &str, figure: Figure, up_is_bad: bool) {
    let p = theme::palette(ui);
    let bad = if up_is_bad {
        figure.growth > 0
    } else {
        figure.growth < 0
    };
    ui.allocate_ui(vec2(96.0, 64.0), |ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(figure.recent.to_string())
                    .font(theme::semibold(text::LARGE))
                    .color(p.text),
            );
            ui.label(RichText::new(label).color(p.text_secondary));
            ui.label(
                RichText::new(format!("{:+}%", figure.growth)).color(if bad {
                    p.error
                } else {
                    p.primary
                }),
            );
        });
    });
}

type Series<'a> = (&'a str, Color32, fn(&DayStats) -> u64);

/// Lines over the days, with a legend; the top of the box is the largest value.
#[allow(clippy::cast_precision_loss)] // counts and a handful of days
fn chart(ui: &mut Ui, days: &[DayStats], series: &[Series<'_>]) {
    let p = theme::palette(ui);
    ui.add_space(space::L);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(space::XL);
        for (name, color, _) in series {
            ui.label(RichText::new(*name).color(*color));
            ui.add_space(space::M);
        }
    });
    let mut sorted = days.to_vec();
    sorted.sort_by_key(|d| d.time);
    let top = series
        .iter()
        .flat_map(|(_, _, f)| sorted.iter().map(f))
        .max()
        .unwrap_or(0)
        .max(1);
    ui.horizontal(|ui| {
        ui.add_space(space::XL);
        ui.label(RichText::new(top.to_string()).color(p.text_secondary));
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::hover());
    let rect = rect.shrink2(vec2(16.0, 2.0));
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.divider));
    let step = rect.width() / (sorted.len().saturating_sub(1).max(1)) as f32;
    for (_, color, value) in series {
        let points: Vec<Pos2> = sorted
            .iter()
            .enumerate()
            .map(|(i, d)| {
                Pos2::new(
                    rect.left() + step * i as f32,
                    rect.bottom() - rect.height() * value(d) as f32 / top as f32,
                )
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(1.5, *color)));
    }
}
