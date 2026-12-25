//! "Since you were away": one line above the log of a chat that was opened with many or old
//! unread messages, with jumps to what one looks for, and a summary of who wrote and what was
//! shared ([`State::away_digest`]).

use std::sync::Arc;

use egui::{Context, Margin, RichText, ScrollArea, Ui};
use zalor_model::{AwayDigest, ConvId, State};

use crate::components::button::Button;
use crate::components::dialog;
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::components::section;
use crate::i18n::{t, tf};
use crate::tokens::{pad, space};
use crate::{icons, modal, theme};

/// Unread messages from which the bar shows for a short absence too.
const MANY: u32 = 10;
/// And the fewest for a long one.
const FEW: u32 = 3;
/// A window lower than this gets the bar on one line.
const SHORT: f32 = 500.0;

#[derive(Default)]
pub(crate) struct AwayBar {
    /// The chat and first unread row the rest belongs to.
    of: Option<(ConvId, u64)>,
    closed: bool,
    summary: bool,
    /// How often each jump was pressed: it goes through its rows.
    pressed: [usize; 4],
    /// The digest, and the model and minute it was made from: making it reads every new message.
    made: Option<((u64, u64, i64), Arc<AwayDigest>)>,
}

/// One jump of the bar.
fn jump(ui: &mut Ui, label: &'static str, rows: &[u64], pressed: &mut usize, to: &mut Option<u64>) {
    if rows.is_empty() {
        return;
    }
    let label = tf(label, &[("n", &rows.len().to_string())]);
    if Button::secondary(&label).one_line().show(ui).clicked() {
        *to = Some(rows[*pressed % rows.len()]);
        *pressed += 1;
    }
}

impl AwayBar {
    /// Draws the bar as a top panel of the conversation; the row to scroll to.
    pub(crate) fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Option<u64> {
        let first = state.first_unread(conv)?;
        if state.unread_at_open(conv) < FEW {
            return None;
        }
        let of = Some((conv.clone(), first));
        if self.of != of {
            *self = Self {
                of,
                ..Self::default()
            };
        }
        if self.closed {
            return None;
        }
        let now = crate::time_fmt::now();
        let key = (state.changes(), state.data_epoch(), now.millis() / 60_000);
        if self.made.as_ref().is_none_or(|m| m.0 != key) {
            self.made = Some((key, Arc::new(state.away_digest(conv, now)?)));
        }
        let digest = self.made.as_ref()?.1.clone();
        if !(digest.count >= MANY || (digest.long && digest.count >= FEW)) {
            return None;
        }
        let mut to = None;
        let p = theme::palette(ui);
        egui::Panel::top("zalor-away-bar")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(Margin::symmetric(pad::M, pad::S)),
            )
            .show(ui, |ui| {
                let title = tf("catchup.away", &[("n", &digest.count.to_string())]);
                // A phone held sideways has no height to give: one line, the count first.
                let short = ui.ctx().content_rect().height() < SHORT;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if IconButton::new(icons::X, t("catchup.away_close"))
                            .show(ui)
                            .clicked()
                        {
                            self.closed = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            if short {
                                self.jumps(ui, &digest, Some(&title), &mut to);
                            } else {
                                let title = RichText::new(&title).color(p.text);
                                ui.add(egui::Label::new(title).truncate());
                            }
                        });
                    });
                });
                if !short {
                    self.jumps(ui, &digest, None, &mut to);
                }
            });
        if self.summary {
            let (picked, closed) = summary(ui.ctx(), state, &digest);
            to = picked.or(to);
            self.summary = !closed && picked.is_none();
        }
        to
    }

    /// The jumps, on one line that scrolls sideways, after `title` when given.
    fn jumps(
        &mut self,
        ui: &mut Ui,
        digest: &AwayDigest,
        title: Option<&str>,
        to: &mut Option<u64>,
    ) {
        let row = ScrollArea::horizontal()
            .id_salt("zalor-away-jumps")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(title) = title {
                        ui.label(title);
                    }
                    if Button::secondary(t("catchup.away_first"))
                        .one_line()
                        .show(ui)
                        .clicked()
                    {
                        *to = Some(digest.first);
                    }
                    let [mentions, replies, polls, files] = &mut self.pressed;
                    let rows =
                        |list: &[(u64, String)]| -> Vec<u64> { list.iter().map(|l| l.0).collect() };
                    jump(ui, "catchup.away_mentions", &digest.mentions, mentions, to);
                    jump(ui, "catchup.away_replies", &digest.replies, replies, to);
                    jump(ui, "catchup.away_polls", &digest.polls, polls, to);
                    jump(ui, "catchup.away_files", &rows(&digest.files), files, to);
                    if Button::secondary(t("catchup.away_details"))
                        .one_line()
                        .show(ui)
                        .clicked()
                    {
                        self.summary = true;
                    }
                });
            });
        finger_scroll(ui, &row);
    }
}

/// Who wrote, and the files and links: a press on one scrolls to its message.
fn summary(ctx: &Context, state: &State, digest: &AwayDigest) -> (Option<u64>, bool) {
    let title = tf("catchup.away", &[("n", &digest.count.to_string())]);
    let (picked, closed) = modal::show(ctx, "zalor-away-summary", &title, 360.0, true, |ui| {
        let mut picked = None;
        let height = (ui.ctx().content_rect().height() - 160.0).max(80.0);
        let scroll = ScrollArea::vertical().max_height(height).show(ui, |ui| {
            dialog::body(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
                section::title(ui, t("catchup.away_writers"));
                for (user, n) in &digest.writers {
                    ui.label(format!("{} · {n}", state.display_name(user)));
                }
                for (title, list) in [
                    ("catchup.away_files", &digest.files),
                    ("catchup.away_links", &digest.links),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    section::title(ui, &tf(title, &[("n", &list.len().to_string())]));
                    for (uid, name) in list {
                        // Shown, not opened: the press goes to the message.
                        let name: String = name.chars().take(60).collect();
                        if Button::text(&name).show(ui).clicked() {
                            picked = Some(*uid);
                        }
                    }
                }
            });
        });
        finger_scroll(ui, &scroll);
        picked
    });
    (picked, closed)
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_away_summary_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let long = || crate::test_support::LONG.to_owned();
        let digest = AwayDigest {
            first: 1,
            count: 1234,
            since: zalor_model::Timestamp(1_000),
            mentions: vec![1],
            replies: vec![1],
            polls: vec![1],
            files: vec![(1, long())],
            links: vec![(1, format!("https://example.com/{}", long()))],
            writers: vec![(zalor_model::UserId::new("2"), 1234)],
            tally: zalor_model::Tally::default(),
            long: true,
        };
        fits_a_finger("zalor-away-summary", |ui| {
            summary(ui.ctx(), core.state(), &digest);
        });
    }
}
