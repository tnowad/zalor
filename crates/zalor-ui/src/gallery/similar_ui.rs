//! The review of look-alike downloaded pictures: nothing is removed without it, and one of
//! each group always stays.

use std::collections::{BTreeSet, HashMap};

use egui::{
    ColorImage, Id, RichText, Role, ScrollArea, Sense, TextureHandle, Ui, Vec2, WidgetInfo,
};
use zalor_model::State;
use zalor_model::gallery::{SimilarGroup, SimilarPicture};
use zalor_model::storage::format_bytes;

use super::view::View;
use super::{Action, chat_name, date_text};
use crate::CopyGroup;
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::focus_ring;
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::tokens::{pad, radius, space, text};
use crate::{icons, theme};

#[cfg(test)]
thread_local! {
    /// How many items the page has looked at, to see that it does not walk the gallery.
    pub(crate) static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const CELL: f32 = 128.0;
/// The groups drawn at a time.
const PAGE: usize = 20;

#[derive(Default)]
pub(super) struct Review {
    pub open: bool,
    ticked: BTreeSet<String>,
    /// The preselection was made for the answer on screen.
    preselected: bool,
    gone: BTreeSet<String>,
    textures: HashMap<String, TextureHandle>,
    shown: usize,
}

impl Review {
    pub fn open(&mut self) {
        *self = Self {
            open: true,
            shown: PAGE,
            ..Self::default()
        };
    }

    /// These files are on their way out.
    pub fn removed(&mut self, urls: &[String]) {
        for url in urls {
            self.ticked.remove(url);
            self.gone.insert(url.clone());
        }
    }

    /// The removal was taken back: they are shown again, ticked as they were.
    pub fn restored(&mut self, urls: &[String]) {
        for url in urls {
            if self.gone.remove(url) {
                self.ticked.insert(url.clone());
            }
        }
    }

    /// Draws the page; the groups to remove from when the button was pressed.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &State,
        view: &View,
        out: &mut Vec<Action>,
    ) -> Option<Vec<CopyGroup>> {
        let p = theme::palette(ui);
        // Only pictures of chats that may be shown, each with where it is from.
        let mut from: HashMap<&str, (String, String)> = HashMap::new();
        let answer = state.gallery().similar();
        for picture in answer
            .iter()
            .flat_map(|(groups, _)| groups.iter().flat_map(|g| &g.pictures))
        {
            let item = view
                .by_url
                .get(&picture.url)
                .and_then(|at| view.items.get(*at));
            #[cfg(test)]
            LOOKED.with(|n| n.set(n.get() + 1));
            if let Some(i) = item
                && state.gallery_chat_shown(&i.conv)
                && state.gallery().holds(i)
            {
                from.insert(
                    picture.url.as_str(),
                    (chat_name(state, &i.conv), date_text(i.ts)),
                );
            }
        }
        let groups: Vec<(bool, Vec<&SimilarPicture>)> = answer
            .map(|(groups, _)| {
                groups
                    .iter()
                    .filter_map(|g: &SimilarGroup| {
                        let pictures: Vec<_> = g
                            .pictures
                            .iter()
                            .filter(|p| {
                                from.contains_key(p.url.as_str()) && !self.gone.contains(&p.url)
                            })
                            .collect();
                        (pictures.len() > 1).then_some((g.exact, pictures))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Extra copies of the very same file are ticked; alike ones are the user's to tick.
        if answer.is_some() && !self.preselected {
            self.preselected = true;
            for (exact, pictures) in &groups {
                if *exact {
                    self.ticked
                        .extend(pictures.iter().skip(1).map(|p| p.url.clone()));
                }
            }
        }
        let remove = self.head(ui, &groups, out);
        if state.gallery().searching_similar() {
            crate::components::loading::show(ui, Some(t("gal.similar_searching")));
            return None;
        }
        if groups.is_empty() {
            EmptyState::new(t("gal.similar_none"))
                .detail(t("gal.similar_none_detail"))
                .show(ui);
            return None;
        }
        let scrolled = ScrollArea::vertical()
            .id_salt("gallery-similar")
            .auto_shrink(false)
            .show(ui, |ui| {
                let frame = egui::Frame::new().inner_margin(pad::M);
                frame.show(ui, |ui| {
                    let gap = ui.spacing().item_spacing.x;
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a few columns"
                    )]
                    let columns = ((ui.available_width() + gap) / (CELL + gap)).max(1.0) as usize;
                    for (at, (exact, pictures)) in groups.iter().take(self.shown).enumerate() {
                        ui.add_space(space::M);
                        ui.label(
                            RichText::new(t(if *exact { "gal.same" } else { "gal.alike" }))
                                .font(theme::semibold(text::BODY))
                                .color(p.text),
                        );
                        for row in pictures.chunks(columns) {
                            ui.horizontal_top(|ui| {
                                for picture in row {
                                    let from = from.get(picture.url.as_str());
                                    self.picture(ui, at, picture, pictures, from);
                                }
                            });
                        }
                    }
                    if groups.len() > self.shown
                        && Button::secondary(t("gal.more")).show(ui).clicked()
                    {
                        self.shown += PAGE;
                    }
                });
            });
        finger_scroll(ui, &scrolled);
        remove
    }

    /// The title, what this is, and the button that removes the ticked ones.
    fn head(
        &mut self,
        ui: &mut Ui,
        groups: &[(bool, Vec<&SimilarPicture>)],
        out: &mut Vec<Action>,
    ) -> Option<Vec<CopyGroup>> {
        let p = theme::palette(ui);
        let chosen: Vec<&SimilarPicture> = groups
            .iter()
            .flat_map(|(_, g)| g.iter())
            .copied()
            .filter(|p| self.ticked.contains(&p.url))
            .collect();
        let bytes: u64 = chosen.iter().map(|p| p.size).sum();
        let urls: Vec<String> = chosen.iter().map(|p| p.url.clone()).collect();
        let mut remove = false;
        egui::Frame::new().inner_margin(pad::M).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if IconButton::new(icons::CARET_LEFT, t("gal.back"))
                    .show(ui)
                    .clicked()
                {
                    self.open = false;
                    out.push(Action::CloseSimilar);
                }
                ui.label(
                    RichText::new(t("gal.similar"))
                        .font(theme::semibold(text::LARGE))
                        .color(p.text),
                );
            });
            ui.add(
                egui::Label::new(RichText::new(t("gal.similar_hint")).color(p.text_secondary))
                    .wrap(),
            );
            if !urls.is_empty() {
                let words = tf(
                    "gal.remove_n",
                    &[
                        ("n", &urls.len().to_string()),
                        ("size", &format_bytes(bytes)),
                    ],
                );
                remove = Button::danger(&words).show(ui).clicked();
            }
        });
        remove.then(|| {
            groups
                .iter()
                .filter_map(|(exact, pictures)| {
                    let (remove, keep): (Vec<&SimilarPicture>, Vec<&SimilarPicture>) =
                        pictures.iter().partition(|p| self.ticked.contains(&p.url));
                    let urls = |v: Vec<&SimilarPicture>| v.iter().map(|p| p.url.clone()).collect();
                    (!remove.is_empty()).then(|| CopyGroup {
                        exact: *exact,
                        remove: urls(remove),
                        keep: urls(keep),
                    })
                })
                .collect()
        })
    }

    fn picture(
        &mut self,
        ui: &mut Ui,
        group: usize,
        picture: &SimilarPicture,
        all: &[&SimilarPicture],
        from: Option<&(String, String)>,
    ) {
        let p = theme::palette(ui);
        let on = self.ticked.contains(&picture.url);
        // The last one left of a group stays.
        let last = !on && all.iter().filter(|o| !self.ticked.contains(&o.url)).count() <= 1;
        let (chat, date) = from
            .map(|f| (f.0.as_str(), f.1.as_str()))
            .unwrap_or_default();
        let details = format!(
            "{}×{} · {}",
            picture.width,
            picture.height,
            format_bytes(picture.size)
        );
        let name = format!("{chat}, {date}, {details}");
        ui.vertical(|ui| {
            ui.set_width(CELL);
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::CheckBox, !last, on, &name));
            ui.painter().rect_filled(rect, radius::CARD, p.input_bg);
            if ui.is_rect_visible(rect)
                && let Some(texture) = self.texture(ui, group, picture)
            {
                let size = texture.size_vec2();
                let scale = (CELL / size.x).min(CELL / size.y);
                let inner = egui::Rect::from_center_size(rect.center(), size * scale);
                ui.painter().image(
                    texture.id(),
                    inner,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    crate::tokens::overlay::UNTINTED,
                );
            }
            if on {
                ui.painter().rect_stroke(
                    rect,
                    radius::CARD,
                    egui::Stroke::new(3.0, p.primary),
                    egui::StrokeKind::Inside,
                );
            }
            focus_ring(ui, &response, rect, radius::CARD, p.primary);
            if response.clicked() && !last {
                if on {
                    self.ticked.remove(&picture.url);
                } else {
                    self.ticked.insert(picture.url.clone());
                }
            }
            let state = t(if on { "gal.will_remove" } else { "gal.keep" });
            let color = if on { p.primary } else { p.text };
            ui.label(RichText::new(state).size(text::CAPTION).color(color));
            for line in [details.as_str(), chat, date] {
                let line = RichText::new(line)
                    .size(text::CAPTION)
                    .color(p.text_secondary);
                ui.add(egui::Label::new(line).truncate());
            }
        });
    }

    fn texture(
        &mut self,
        ui: &Ui,
        group: usize,
        picture: &SimilarPicture,
    ) -> Option<TextureHandle> {
        if let Some(texture) = self.textures.get(&picture.url) {
            return Some(texture.clone());
        }
        let size = [
            picture.preview_width as usize,
            picture.preview_height as usize,
        ];
        if picture.preview.len() != size[0] * size[1] * 4 || picture.preview.is_empty() {
            return None;
        }
        let image = ColorImage::from_rgba_unmultiplied(size, &picture.preview);
        let name = Id::unique(("gallery-similar", group, self.textures.len()));
        let texture = crate::texture::load(
            ui.ctx(),
            format!("{name:?}"),
            image,
            egui::TextureOptions::LINEAR,
        )?;
        self.textures.insert(picture.url.clone(), texture.clone());
        Some(texture)
    }
}

#[cfg(test)]
mod removal_tests {
    use super::Review;

    #[test]
    fn what_could_not_be_removed_shows_again() {
        let mut review = Review::default();
        let urls = ["a".to_owned(), "b".to_owned()];
        review.removed(&urls);
        review.restored(&urls[1..]);
        assert_eq!(review.gone.iter().collect::<Vec<_>>(), ["a"]);
    }
}
