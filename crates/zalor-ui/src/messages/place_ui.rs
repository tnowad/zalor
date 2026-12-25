//! Places and live locations: what a card says, the dialog it opens, and a chat's list of them.
//!
//! Nothing here asks a third party for anything: no map picture is loaded, and a map site or app
//! is opened only by its button. The address is built from the numbers alone
//! ([`Location::coords`]). zalor never reads this device's position, so it shows no distance.

use egui::{Context, Id, OpenUrl, RichText, ScrollArea, Ui};
use zalor_model::{ConvId, Location, Message, MessageBody, State, Timestamp};

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::i18n::{t, tf};
use crate::tokens::{size, space, text};
use crate::{icons, modal, theme, time_fmt};

/// Places listed in the info panel before "Show all".
const SHOWN: usize = 8;
/// An address is cut to this on a card, so that the numbers stay in view; the dialog has it all.
const CARD_ADDRESS: usize = 80;

fn want_id() -> Id {
    Id::unique("zalor-place-want")
}

/// Asks the open conversation to show the place of its message `uid`.
pub(crate) fn request(ctx: &Context, uid: u64) {
    ctx.data_mut(|d| d.insert_temp(want_id(), uid));
    ctx.request_repaint();
}

/// The request, when it is for a message of `conv`: several windows may each show a
/// conversation, and one must not take another's.
fn take_request(ctx: &Context, state: &State, conv: &ConvId) -> Option<u64> {
    let uid = ctx.data(|d| d.get_temp::<u64>(want_id()))?;
    state.messages(conv)?.by_uid(uid)?;
    ctx.data_mut(|d| d.remove_temp::<u64>(want_id()))
}

/// What a place is called.
pub(crate) fn title(place: &Location) -> String {
    if place.live.is_some() {
        t("place.live").to_owned()
    } else if place.label.is_empty() {
        t("parts.location").to_owned()
    } else {
        place.label.clone()
    }
}

fn clock(at: Timestamp) -> String {
    time_fmt::local_naive(at)
        .map(|t| t.format("%H:%M %d/%m").to_string())
        .unwrap_or_default()
}

/// The lines that tell how a live location stands, and where it was.
fn live_lines(place: &Location, sharer: &str) -> Vec<String> {
    let Some(live) = &place.live else {
        return Vec::new();
    };
    let mut lines = vec![tf("place.shared_by", &[("name", sharer)])];
    let at = place.coords_text();
    if let Some(when) = live.ended_at {
        let time = clock(when);
        lines.push(if time.is_empty() {
            t("place.ended_plain").to_owned()
        } else {
            tf("place.ended", &[("time", &time)])
        });
        lines.extend(at.map(|at| tf("place.last", &[("at", &at)])));
    } else {
        lines.push(t("place.follow").to_owned());
        lines.extend(at.map(|at| tf("place.reported", &[("at", &at)])));
    }
    lines
}

/// The body and footer of a place's card. `sharer` is who sent it.
pub(crate) fn card_text(place: &Location, sharer: &str) -> (String, String) {
    let mut lines = live_lines(place, sharer);
    if place.live.is_none() {
        if !place.address.is_empty() {
            let mut address: String = place.address.chars().take(CARD_ADDRESS).collect();
            if address.len() < place.address.len() {
                address.push('\u{2026}');
            }
            lines.push(address);
        }
        lines.push(
            place
                .coords_text()
                .unwrap_or_else(|| t("place.unreadable").to_owned()),
        );
    }
    let footer = if place.coords().is_some() {
        t("place.view").to_owned()
    } else {
        String::new()
    };
    (lines.join("\n"), footer)
}

/// The dialog of one place.
pub(crate) struct PlaceDialog {
    conv: ConvId,
    uid: u64,
    copied: bool,
}

impl PlaceDialog {
    /// The dialog a click asked for since the last call, over `conv`.
    pub(crate) fn wanted(ctx: &Context, state: &State, conv: &ConvId) -> Option<Self> {
        take_request(ctx, state, conv).map(|uid| Self {
            conv: conv.clone(),
            uid,
            copied: false,
        })
    }

    /// Draws it. Returns whether it is done: closed, or its message is gone or was recalled.
    pub(crate) fn show(&mut self, ctx: &Context, state: &State, conv: &ConvId) -> bool {
        let found = state
            .messages(conv)
            .and_then(|w| w.by_uid(self.uid))
            .filter(|_| conv == &self.conv)
            .and_then(|m| match &m.body {
                MessageBody::Location(place) => Some((m, place)),
                _ => None,
            });
        let Some((message, place)) = found else {
            return true;
        };
        let blocked = state.sharing_blocked(conv);
        let ((), closed) =
            modal::show(ctx, "zalor-place", t("parts.location"), 400.0, true, |ui| {
                self.body(ui, state, message, place, blocked);
            });
        closed
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        state: &State,
        message: &Message,
        place: &Location,
        blocked: bool,
    ) {
        let p = theme::palette(ui);
        let room = ui.ctx().content_rect().height() - size::HEADER - space::XXL;
        ScrollArea::vertical()
            .id_salt("zalor-place-body")
            .max_height(room.min(520.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                crate::components::dialog::body(ui, |ui| {
                    let name = RichText::new(title(place))
                        .font(theme::semibold(text::TITLE))
                        .color(p.text);
                    ui.add(egui::Label::new(name).wrap());
                    if place.live.is_some() {
                        let sharer = sharer(state, message);
                        for line in live_lines(place, &sharer) {
                            ui.label(line);
                        }
                    } else {
                        if !place.address.is_empty() {
                            ui.label(&place.address);
                        }
                        match place.coords_text() {
                            Some(at) => ui.label(RichText::new(at).color(p.text_secondary)),
                            None => ui.label(t("place.unreadable")),
                        };
                    }
                    if place.coords().is_none() {
                        return;
                    }
                    ui.add_space(space::M);
                    if blocked {
                        ui.label(RichText::new(t("place.blocked")).color(p.text_secondary));
                        return;
                    }
                    self.actions(ui, place);
                });
            });
    }

    fn actions(&mut self, ui: &mut Ui, place: &Location) {
        let copy = if self.copied {
            t("viewer.copied")
        } else {
            t("place.copy")
        };
        if Button::secondary(copy).full_width().show(ui).clicked()
            && let Some(at) = place.coords_text()
        {
            ui.ctx().copy_text(at);
            self.copied = true;
        }
        let (targets, note) = map_targets(place, cfg!(target_os = "android"));
        for (label, url) in targets {
            ui.add_space(space::S);
            if Button::secondary(label).full_width().show(ui).clicked() {
                ui.ctx().open_url(OpenUrl::new_tab(url));
            }
        }
        ui.add_space(space::S);
        ui.label(RichText::new(note).color(theme::palette(ui).text_secondary));
    }
}

/// The buttons that open `place` elsewhere, and what opening it gives away. Android has its own
/// choice of map apps; elsewhere the choice is between map sites.
fn map_targets(place: &Location, android: bool) -> (Vec<(&'static str, String)>, &'static str) {
    if android {
        let app = place.geo_url().map(|u| (t("place.open_app"), u));
        (app.into_iter().collect(), t("place.app_note"))
    } else {
        let sites = [
            place.osm_url().map(|u| (t("place.open_osm"), u)),
            place.google_url().map(|u| (t("place.open_google"), u)),
        ];
        (sites.into_iter().flatten().collect(), t("place.site_note"))
    }
}

/// Who sent `message`.
pub(crate) fn sharer(state: &State, message: &Message) -> String {
    if message.outgoing {
        t("event.you").to_owned()
    } else {
        state.display_name(&message.sender).to_owned()
    }
}

/// One entry of a chat's list of places.
pub(crate) struct Entry {
    uid: u64,
    title: String,
    detail: String,
}

/// The entry of `message`, when it is a place.
pub(crate) fn entry(message: &Message) -> Option<Entry> {
    let MessageBody::Location(place) = &message.body else {
        return None;
    };
    let mut detail = vec![clock(message.ts)];
    if !place.address.is_empty() {
        detail.push(place.address.clone());
    } else if let Some(at) = place.coords_text() {
        detail.push(at);
    }
    Some(Entry {
        uid: message.uid,
        title: title(place),
        detail: detail.join(" \u{b7} "),
    })
}

/// The rows of the info panel's "Places", newest first.
pub(crate) fn rows(ui: &mut Ui, conv: &ConvId, entries: &[Entry]) {
    if entries.is_empty() {
        EmptyState::new(t("info.no_places")).compact().show(ui);
        return;
    }
    let all = Id::unique(("zalor-places-all", conv.as_str()));
    let expanded = ui.data(|d| d.get_temp::<bool>(all)).unwrap_or(false);
    let shown = if expanded { entries.len() } else { SHOWN };
    for e in entries.iter().take(shown) {
        let row = ListRow::new(Id::unique(("zalor-place-row", e.uid)), &e.title)
            .icon(icons::MAP_PIN)
            .subtitle(&e.detail);
        if row.show(ui).clicked() {
            request(ui.ctx(), e.uid);
        }
    }
    if !expanded && entries.len() > SHOWN {
        let more = tf(
            "common.and_more",
            &[("n", &(entries.len() - SHOWN).to_string())],
        );
        if Button::text(&more).show(ui).clicked() {
            ui.data_mut(|d| d.insert_temp(all, true));
        }
    }
}

#[cfg(test)]
#[path = "place_ui_tests.rs"]
mod tests;

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_place_fits() {
        let (model, _commands) = crate::test_support::chats();
        let conv = zalor_model::ConvId::new("u:2");
        let mut core = model.lock();
        core.apply(zalor_model::ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: zalor_model::IncomingMessage {
                server_id: zalor_model::MsgId::new("p1"),
                local_id: None,
                sender: zalor_model::UserId::new("2"),
                ts: zalor_model::Timestamp(1_700_000_100_000),
                body: zalor_model::MessageBody::Location(zalor_model::Location {
                    label: crate::test_support::LONG.into(),
                    lat: "21.0285".into(),
                    lng: "105.8542".into(),
                    ..zalor_model::Location::default()
                }),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let uid = core
            .state()
            .messages(&conv)
            .and_then(|w| w.last())
            .expect("it")
            .uid;
        let mut dialog = PlaceDialog {
            conv: conv.clone(),
            uid,
            copied: false,
        };
        fits_a_finger("zalor-place", |ui| {
            dialog.show(ui.ctx(), core.state(), &conv);
        });
    }
}
