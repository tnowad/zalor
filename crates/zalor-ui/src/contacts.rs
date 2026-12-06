//! The contacts screen (docs/ui-reference.md §2 S7, §5 step 12): a nav column (Friends; the
//! other lists need model data first) and the friends list, grouped by first letter, with a
//! search field. Clicking a friend opens the 1-1 conversation when there is one.

use crate::i18n::{t, tf};
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, ScrollArea, Sense, Ui, vec2};
use zalor_model::text::{fold_vietnamese, matches_search};
use zalor_model::{ConvId, Profile, State};

use crate::{avatar, chat_list, icons, theme};

const ROW_HEIGHT: f32 = 64.0;
const NAV_ROW: f32 = 44.0;

#[derive(Default)]
pub struct ContactsView {
    search: String,
}

/// The friends to show, sorted the Vietnamese way (accents folded, case ignored), with the
/// letter that starts each group.
pub fn grouped<'a>(state: &'a State, search: &str) -> Vec<(char, Vec<&'a Profile>)> {
    let mut people: Vec<(String, &Profile)> = state
        .profiles()
        .filter(|p| search.is_empty() || matches_search(&p.display_name, search))
        .map(|p| (fold_vietnamese(&p.display_name).to_lowercase(), p))
        .collect();
    people.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.display_name.cmp(&b.1.display_name)));
    let mut groups: Vec<(char, Vec<&Profile>)> = Vec::new();
    for (key, profile) in people {
        let letter = key
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)
            .map_or('#', |c| c.to_ascii_uppercase());
        match groups.last_mut() {
            Some((l, list)) if *l == letter => list.push(profile),
            _ => groups.push((letter, vec![profile])),
        }
    }
    groups
}

impl ContactsView {
    /// The nav column (drawn in the chat-list panel's place).
    pub fn nav(ui: &mut Ui) {
        let p = theme::palette(ui);
        ui.add_space(8.0);
        for (icon, label, enabled) in [
            (icons::USER, t("contacts.friends"), true),
            (icons::USERS_THREE, t("contacts.groups"), false),
            (icons::USER_PLUS, t("contacts.requests"), false),
            (icons::IDENTIFICATION_CARD, t("contacts.invitations"), false),
        ] {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), NAV_ROW), Sense::hover());
            if enabled {
                ui.painter().rect_filled(
                    rect.shrink2(vec2(4.0, 2.0)),
                    CornerRadius::same(6),
                    p.row_selected,
                );
            } else {
                response.on_hover_text(t("contacts.coming_soon"));
            }
            let color = if enabled { p.text } else { p.text_secondary };
            ui.painter().text(
                Pos2::new(rect.min.x + 22.0, rect.center().y),
                Align2::CENTER_CENTER,
                icon,
                FontId::proportional(18.0),
                color,
            );
            ui.painter().text(
                Pos2::new(rect.min.x + 42.0, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                if enabled {
                    theme::semibold(14.0)
                } else {
                    theme::regular(14.0)
                },
                color,
            );
        }
    }

    /// The friends page. Returns the conversation to open.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        let p = theme::palette(ui);
        let mut open = None;
        egui::Panel::top("zalor-contacts-header")
            .exact_size(64.0)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new(icons::ADDRESS_BOOK)
                            .size(20.0)
                            .color(p.text),
                    );
                    ui.label(
                        egui::RichText::new(t("contacts.friends_list"))
                            .font(theme::semibold(16.0))
                            .color(p.text),
                    );
                });
            });
        let frame = egui::Frame::new()
            .fill(p.page_bg)
            .inner_margin(egui::Margin::same(16));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let groups = grouped(state, &self.search);
            let count: usize = groups.iter().map(|(_, g)| g.len()).sum();
            ui.label(
                egui::RichText::new(tf("contacts.friends_n", &[("count", &count.to_string())]))
                    .font(theme::semibold(14.0))
                    .color(p.text),
            );
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(p.surface)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(ui.available_height());
                    chat_list::search_field(ui, "zalor-contacts-search", &mut self.search);
                    ui.add_space(8.0);
                    if groups.is_empty() {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            ui.weak(if self.search.is_empty() {
                                t("contacts.none_loaded")
                            } else {
                                t("common.no_matches")
                            });
                        });
                        return;
                    }
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        for (letter, people) in &groups {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(letter.to_string())
                                    .font(theme::semibold(14.0))
                                    .color(p.text),
                            );
                            for person in people {
                                if let Some(conv) = row(ui, state, person) {
                                    open = Some(conv);
                                }
                            }
                        }
                    });
                });
        });
        open
    }
}

fn row(ui: &mut Ui, state: &State, person: &Profile) -> Option<ConvId> {
    let p = theme::palette(ui);
    let conv = state.direct_conversation(&person.user_id).cloned();
    let sense = if conv.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), sense);
    if !ui.is_rect_visible(rect) {
        return None;
    }
    if response.hovered() && conv.is_some() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.row_hover);
    }
    let center = Pos2::new(rect.min.x + 8.0 + 24.0, rect.center().y);
    avatar::show(
        ui,
        state,
        center,
        48.0,
        (&person.display_name, person.user_id.as_str()),
        person.avatar_url.as_deref(),
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        person.display_name.clone(),
        theme::semibold(15.0),
        p.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 80.0);
    let name = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 68.0, rect.center().y - name.size().y / 2.0),
        name,
        Color32::PLACEHOLDER,
    );
    let response = if conv.is_some() {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t("contacts.open_conversation"))
    } else {
        response.on_hover_text(t("contacts.no_conversation"))
    };
    if response.clicked() { conv } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, UserId};

    #[test]
    fn friends_group_by_folded_first_letter() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let person = |id: &str, name: &str| Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: None,
        };
        s.apply(ClientEvent::ProfilesLoaded(vec![
            person("1", "Đức"),
            person("2", "an"),
            person("3", "Ánh"),
            person("4", "Bình"),
            person("5", "123"),
            person("me", "Tôi"),
        ]));
        let groups: Vec<(char, Vec<&str>)> = grouped(&s, "")
            .into_iter()
            .map(|(l, g)| (l, g.iter().map(|p| p.display_name.as_str()).collect()))
            .collect();
        assert_eq!(
            groups,
            [
                ('#', vec!["123"]),
                ('A', vec!["an", "Ánh"]),
                ('B', vec!["Bình"]),
                ('D', vec!["Đức"]),
            ]
        );
        assert_eq!(grouped(&s, "binh").len(), 1);
    }
}
