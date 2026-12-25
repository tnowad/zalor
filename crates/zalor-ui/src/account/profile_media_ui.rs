//! Profile pictures and covers: viewing them full size, the cover banner, the account's earlier
//! pictures, and the "Allow them to view my activities" box of friend requests.

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::loading;
use crate::tokens::pad;
use egui::{Context, Rect, Response, Sense, Ui, vec2};
use zalor_model::{OldAvatar, State, UserId};

use crate::components::scroll::finger_scroll;
use crate::contacts::ContactsAction;
use crate::i18n::t;
use crate::image_viewer::{self, ViewerItem};
use crate::model::ModelCore;
use crate::{media, message_parts, modal, theme};

/// Opens the image viewer on one picture (which offers saving and copying it).
pub(crate) fn view(ctx: &Context, url: &str, name: &str) {
    image_viewer::open(
        ctx,
        vec![ViewerItem {
            url: url.to_owned(),
            name: name.to_owned(),
            thumb_url: url.to_owned(),
            origin: None,
        }],
        0,
    );
}

/// The cover picture filling `rect`; grey while it loads.
pub(crate) fn paint_cover_picture(ui: &Ui, state: &State, rect: Rect, url: &str) {
    match media::texture(ui, state, url) {
        Some(texture) => message_parts::paint_cover(ui, &texture, rect, 0.0),
        None => {
            ui.painter()
                .rect_filled(rect, 0.0, theme::palette(ui).input_bg);
        }
    }
}

/// The cover as a banner across the column; click to view it.
pub(crate) fn cover_banner(ui: &mut Ui, state: &State, url: &str) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, width * 0.4), Sense::click());
    crate::components::named(&response, || t("profile.view_cover").to_owned());
    paint_cover_picture(ui, state, rect, url);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("profile.view_cover"))
}

/// The box sent along with a friend request or its acceptance; ticked unless the user unticks it.
pub(crate) fn activities_box(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    actions: &mut Vec<ContactsAction>,
) {
    let allow = !state.contacts().hides_activities_from(user);
    let id = egui::Id::unique(("allow-activities", user));
    if Checkbox::new(id, allow, t("profile.allow_activities"))
        .show(ui)
        .clicked()
    {
        actions.push(ContactsAction::HideActivities {
            user: user.clone(),
            hide: allow,
        });
    }
}

/// The dialog with the account's earlier profile pictures.
#[derive(Default)]
pub(crate) struct HistoryDialog {
    selected: Option<String>,
}

const THUMB: f32 = 96.0;

impl HistoryDialog {
    /// Draws the dialog; `false` once it is done with.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) -> bool {
        let state = core.state();
        let selected = &mut self.selected;
        let mut in_body = None;
        let (pressed, closed) = modal::show_form(
            ctx,
            "zalor-avatar-history",
            t("myprofile.old_pictures"),
            360.0,
            true,
            selected,
            |ui, selected| in_body = body(ui, state, selected),
            |ui, selected| buttons(ui, state, selected.as_deref()),
        );
        let action = pressed.or(in_body);
        match action {
            Some(Picked::More) => {
                let command = core.state_mut().load_avatar_history(false);
                core.dispatch_all(command);
            }
            Some(Picked::Retry) => {
                let command = core.state_mut().load_avatar_history(true);
                core.dispatch_all(command);
            }
            Some(Picked::View(old)) => {
                view(ctx, &old.url, "zalo-avatar.jpg");
                return false;
            }
            Some(Picked::Use(old)) => {
                let command = core.state_mut().reuse_avatar(old.id);
                core.dispatch(command);
                return false;
            }
            None => {}
        }
        !closed
    }
}

enum Picked {
    More,
    Retry,
    View(OldAvatar),
    Use(OldAvatar),
}

fn body(ui: &mut Ui, state: &State, selected: &mut Option<String>) -> Option<Picked> {
    let p = theme::palette(ui);
    let history = state.my_profile().avatar_history();
    let mut picked = None;
    egui::Frame::new()
        .inner_margin(egui::Margin::same(pad::XL))
        .show(ui, |ui| {
            // Over the middle of the window, where a wheel or a swipe lands.
            let tall = (ui.ctx().content_rect().height() * 0.55).max(200.0);
            let scrolled = egui::ScrollArea::vertical()
                .max_height(tall)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for old in &history.photos {
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(THUMB, THUMB), Sense::click());
                            let chosen = selected.as_deref() == Some(old.id.as_str());
                            crate::components::named_choice(&response, chosen, || {
                                t("profile.view_cover").to_owned()
                            });
                            paint_cover_picture(ui, state, rect, &old.thumb_url);
                            if selected.as_deref() == Some(old.id.as_str()) {
                                ui.painter().rect_stroke(
                                    rect,
                                    0.0,
                                    (3.0, p.primary),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if response.clicked() {
                                *selected = Some(old.id.clone());
                            }
                        }
                    });
                });
            finger_scroll(ui, &scrolled);
            if history.loading {
                loading::compact(ui, None);
            } else if history.failed {
                crate::components::note::error(ui, t("myprofile.old_pictures_failed"));
                if Button::secondary(t("common.retry")).show(ui).clicked() {
                    picked = Some(Picked::Retry);
                }
            } else if history.photos.is_empty() {
                crate::components::note::muted(ui, t("myprofile.no_old_pictures"));
            } else if history.next.is_some()
                && Button::text(t("myprofile.more_pictures"))
                    .show(ui)
                    .clicked()
            {
                picked = Some(Picked::More);
            }
        });
    picked
}

/// What can be done with the chosen picture.
fn buttons(ui: &mut Ui, state: &State, selected: Option<&str>) -> Option<Picked> {
    let history = state.my_profile().avatar_history();
    let chosen = history
        .photos
        .iter()
        .find(|o| selected == Some(o.id.as_str()));
    let mut picked = None;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::XL, 0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if Button::secondary(t("myprofile.view_picture"))
                    .enabled(chosen.is_some())
                    .show(ui)
                    .clicked()
                {
                    picked = chosen.cloned().map(Picked::View);
                }
                if Button::primary(t("myprofile.use_picture"))
                    .enabled(chosen.is_some())
                    .show(ui)
                    .clicked()
                {
                    picked = chosen.cloned().map(Picked::Use);
                }
            });
        });
    picked
}

#[cfg(test)]
mod size_tests {
    use zalor_model::{ClientEvent, MyProfileEvent, OldAvatar};

    use super::*;

    #[test]
    fn the_old_pictures_keep_their_buttons_in_view() {
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let photos = (0..24)
            .map(|i| OldAvatar {
                id: i.to_string(),
                url: format!("https://cdn.test/{i}.jpg"),
                thumb_url: format!("https://cdn.test/{i}-t.jpg"),
            })
            .collect();
        model
            .lock()
            .apply(ClientEvent::MyProfile(MyProfileEvent::AvatarHistory {
                photos,
                next: None,
            }));
        let mut dialog = HistoryDialog::default();
        crate::responsive_tests::fits_a_finger("old pictures", |ui| {
            dialog.show(ui.ctx(), &mut model.lock());
        });
    }
}
