//! Status strips at the top of the chat-list column (docs/ui-reference.md §2 S2, §5 step 7):
//! the connection when it is not online (with a "Reconnect now" button and the countdown to the
//! next retry), a stopped client, the last error, and the progress of "sync messages from phone".
//! They replace the old top status bar.

use crate::clock::Duration;
use crate::i18n::{t, tf};

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::maintenance::MaintenancePhase;
use zalor_model::{ConnectionState, State, SyncPhase, Timestamp};

use crate::{icons, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerAction {
    /// [`zalor_model::Command::Reconnect`].
    Reconnect,
    DismissError,
    CancelSync,
    DismissSync,
    DismissInfo,
    /// The sync suggestion's "Sync now" and close ([`crate::sync_suggest`]).
    SyncNow,
    DismissSyncSuggestion,
    /// The "notifications are off" strip's "Turn on" ([`notifications_off`]).
    TurnOnNotifications,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Normal,
    Warn,
    Error,
}

/// One banner to draw: icon (or a spinner when `None`), text, hover text and close button.
struct Banner {
    icon: Option<&'static str>,
    text: String,
    hover: Option<String>,
    tone: Tone,
    /// A text button (action, label) before the close button.
    button: Option<(BannerAction, &'static str)>,
    close: Option<(BannerAction, &'static str)>,
}

/// "Reconnecting in 5s…", counting down to `retry_at`.
fn reconnecting_text(retry_at: Timestamp, now: Timestamp) -> String {
    let ms = retry_at.millis().saturating_sub(now.millis());
    if ms <= 0 {
        return t("banners.reconnecting").into();
    }
    // Round up, so the count never shows 0 while waiting.
    tf(
        "banners.reconnecting_in",
        &[("s", &((ms + 999) / 1000).to_string())],
    )
}

/// "Zalo's system will upgrade from 10:00 to 12:00, 24/12/2026", while it is announced.
fn maintenance_text(state: &State, now: Timestamp) -> Option<String> {
    let MaintenancePhase::Scheduled { start_ms, end_ms } = state.maintenance().phase(now)? else {
        return None;
    };
    let local = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local))
    };
    let (start, end) = (local(start_ms)?, local(end_ms)?);
    let (day, end_day) = (start.format("%d/%m/%Y"), end.format("%d/%m/%Y"));
    let (from, to) = (start.format("%H:%M"), end.format("%H:%M"));
    let span = if start.date_naive() == end.date_naive() {
        format!("{from} - {to}, {day}")
    } else {
        format!("{from}, {day} - {to}, {end_day}")
    };
    Some(tf("maintenance.banner", &[("span", &span)]))
}

fn maintenance_banner(state: &State, now: Timestamp) -> Option<Banner> {
    let text = maintenance_text(state, now)?;
    Some(Banner {
        icon: Some(icons::WARNING_CIRCLE),
        text: text.clone(),
        hover: Some(text),
        tone: Tone::Warn,
        button: None,
        close: None,
    })
}

fn banners(state: &State, client_gone: bool, now: Timestamp) -> Vec<Banner> {
    let mut out = Vec::new();
    if client_gone {
        out.push(Banner {
            icon: Some(icons::WARNING_CIRCLE),
            text: t("banners.client_stopped").into(),
            hover: None,
            tone: Tone::Error,
            button: None,
            close: None,
        });
    } else if let Some(reason) = state.terminated() {
        out.push(Banner {
            icon: Some(icons::WIFI_SLASH),
            text: tf("banners.disconnected", &[("reason", reason)]),
            hover: Some(reason.to_owned()),
            tone: Tone::Error,
            button: Some((BannerAction::Reconnect, t("banners.reconnect"))),
            close: None,
        });
    } else if state.account().is_some() && !state.session_expired() {
        match state.connection() {
            ConnectionState::Online => {}
            ConnectionState::Connecting => out.push(Banner {
                icon: None,
                text: t("common.connecting").into(),
                hover: None,
                tone: Tone::Normal,
                button: None,
                close: None,
            }),
            ConnectionState::Reconnecting { attempt, retry_at } => out.push(Banner {
                icon: Some(icons::WIFI_SLASH),
                text: reconnecting_text(retry_at, now),
                hover: Some(tf(
                    "banners.connection_lost",
                    &[("attempt", &attempt.to_string())],
                )),
                tone: Tone::Warn,
                button: Some((BannerAction::Reconnect, t("banners.reconnect_now"))),
                close: None,
            }),
            ConnectionState::Offline => out.push(Banner {
                icon: Some(icons::WIFI_SLASH),
                text: t("banners.offline").into(),
                hover: Some(t("banners.offline").into()),
                tone: Tone::Warn,
                button: Some((BannerAction::Reconnect, t("banners.reconnect"))),
                close: None,
            }),
        }
    }
    out.extend(maintenance_banner(state, now));
    if let Some(error) = state.last_error()
        && state.terminated() != Some(error)
    {
        out.push(Banner {
            icon: Some(icons::WARNING_CIRCLE),
            text: error.to_owned(),
            hover: Some(error.to_owned()),
            tone: Tone::Warn,
            button: None,
            close: Some((BannerAction::DismissError, t("common.dismiss"))),
        });
    }
    if let Some(info) = state.info() {
        out.push(Banner {
            icon: Some(icons::CHECK),
            text: info.to_owned(),
            hover: Some(info.to_owned()),
            tone: Tone::Normal,
            button: None,
            close: Some((BannerAction::DismissInfo, t("common.dismiss"))),
        });
    }
    if let Some(sync) = state.sync_status() {
        let active = sync.is_active();
        out.push(Banner {
            icon: if active {
                None
            } else if sync.phase == SyncPhase::Failed {
                Some(icons::WARNING_CIRCLE)
            } else {
                Some(icons::CHECK)
            },
            text: sync.text.clone(),
            hover: Some(sync.text.clone()),
            tone: match sync.phase {
                SyncPhase::NeedsPhone | SyncPhase::Failed => Tone::Warn,
                _ => Tone::Normal,
            },
            button: None,
            close: Some(if active {
                (BannerAction::CancelSync, t("banners.cancel_sync"))
            } else {
                (BannerAction::DismissSync, t("common.dismiss"))
            }),
        });
    }
    out
}

/// Whether [`show`] would draw anything.
pub fn any(state: &State, client_gone: bool) -> bool {
    !banners(state, client_gone, now()).is_empty()
}

/// Draws the banners that apply. Returns what the user clicked.
pub fn show(ui: &mut Ui, state: &State, client_gone: bool) -> Option<BannerAction> {
    let mut action = None;
    if matches!(state.connection(), ConnectionState::Reconnecting { .. }) {
        // The countdown.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    for banner in banners(state, client_gone, now()) {
        if let Some(a) = draw(ui, &banner) {
            action = Some(a);
        }
        ui.add_space(6.0);
    }
    action
}

fn dismissed_id() -> egui::Id {
    egui::Id::unique("zalor-notifications-off-dismissed")
}

/// What is off, as a translation key: message notifications, or only those of calls.
fn off_key(prefs: &crate::app_prefs::NotifyPrefs) -> Option<&'static str> {
    if !prefs.enabled {
        Some("banners.notify_off")
    } else if !prefs.calls {
        Some("banners.call_notify_off")
    } else if !prefs.groups {
        Some("banners.group_notify_off")
    } else {
        None
    }
}

/// Zalo Android's "message / call notifications are off" strip. Closing it hides it until
/// zalor starts again.
pub(crate) fn notifications_off(
    ui: &mut Ui,
    prefs: &crate::app_prefs::NotifyPrefs,
) -> Option<BannerAction> {
    let key = off_key(prefs)?;
    if ui.ctx().data(|d| d.get_temp::<bool>(dismissed_id())) == Some(true) {
        return None;
    }
    // The close button's action only hides the strip, which is handled here.
    let banner = Banner {
        icon: Some(icons::WARNING_CIRCLE),
        text: t(key).into(),
        hover: Some(t(key).into()),
        tone: Tone::Warn,
        button: Some((BannerAction::TurnOnNotifications, t("banners.turn_on"))),
        close: Some((BannerAction::DismissInfo, t("common.dismiss"))),
    };
    let action = draw(ui, &banner);
    ui.add_space(6.0);
    if action == Some(BannerAction::DismissInfo) {
        ui.ctx().data_mut(|d| d.insert_temp(dismissed_id(), true));
        return None;
    }
    action
}

/// The "Sync recent messages" strip.
pub(crate) fn sync_suggestion(ui: &mut Ui) -> Option<BannerAction> {
    let banner = Banner {
        icon: Some(icons::WARNING_CIRCLE),
        text: t("banners.sync_suggest").into(),
        hover: Some(t("banners.sync_suggest_hint").into()),
        tone: Tone::Normal,
        button: Some((BannerAction::SyncNow, t("banners.sync_now"))),
        close: Some((BannerAction::DismissSyncSuggestion, t("common.dismiss"))),
    };
    let action = draw(ui, &banner);
    ui.add_space(6.0);
    action
}

fn now() -> Timestamp {
    let ms = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// A text button at the right end of `rect` (left of `right` px reserved for the close button).
/// Returns the clicked action and the width it took.
fn draw_button(
    ui: &Ui,
    rect: Rect,
    right: f32,
    (action, label): (BannerAction, &'static str),
) -> (Option<BannerAction>, f32) {
    let p = theme::palette(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::semibold(13.0), p.primary);
    let size = galley.size() + vec2(12.0, 8.0);
    let button = Rect::from_center_size(
        Pos2::new(rect.max.x - right - size.x / 2.0, rect.center().y),
        size,
    );
    let response = ui
        .interact(
            button,
            ui.scope_id()
                .with(("banner-button", label, rect.min.y.to_bits())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(
            button,
            CornerRadius::same(4),
            p.primary.gamma_multiply(0.12),
        );
    }
    ui.painter().galley(
        button.center() - galley.size() / 2.0,
        galley,
        Color32::PLACEHOLDER,
    );
    (response.clicked().then_some(action), size.x + 4.0)
}

fn draw(ui: &mut Ui, banner: &Banner) -> Option<BannerAction> {
    let p = theme::palette(ui);
    let (fill, fg) = match banner.tone {
        Tone::Normal => (p.row_hover, p.text),
        Tone::Warn => (p.warn.gamma_multiply(0.15), p.text),
        Tone::Error => (p.error.gamma_multiply(0.15), p.error),
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    let icon_center = Pos2::new(rect.min.x + 16.0, rect.center().y);
    if let Some(icon) = banner.icon {
        ui.painter().text(
            icon_center,
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(15.0),
            fg,
        );
    } else {
        let spinner = Rect::from_center_size(icon_center, vec2(14.0, 14.0));
        egui::Spinner::new()
            .size(14.0)
            .color(fg)
            .paint_at(ui, spinner);
    }
    let mut right = if banner.close.is_some() { 30.0 } else { 8.0 };
    let mut clicked_button = None;
    if let Some(button) = banner.button {
        let (clicked, width) = draw_button(ui, rect, right, button);
        clicked_button = clicked;
        right += width;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(banner.text.clone(), theme::regular(13.0), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 32.0 - right).max(0.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 30.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    if let Some(hover) = &banner.hover {
        response.on_hover_text(hover);
    }
    if clicked_button.is_some() {
        return clicked_button;
    }
    let (close, hint) = banner.close?;
    let x = Rect::from_center_size(
        Pos2::new(rect.max.x - 16.0, rect.center().y),
        vec2(22.0, 22.0),
    );
    let clicked = ui
        .interact(
            x,
            ui.scope_id()
                .with(("banner-close", hint, rect.min.y.to_bits())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked();
    ui.painter().text(
        x.center(),
        Align2::CENTER_CENTER,
        icons::X,
        FontId::proportional(13.0),
        p.text_secondary,
    );
    clicked.then_some(close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, SyncStatus, UserId};

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        s
    }

    const NOW: Timestamp = Timestamp::from_millis(100_000);

    fn texts(s: &State, gone: bool) -> Vec<String> {
        banners(s, gone, NOW).into_iter().map(|b| b.text).collect()
    }

    fn button(s: &State) -> Option<BannerAction> {
        banners(s, false, NOW).first()?.button.map(|b| b.0)
    }

    #[test]
    fn banners_follow_the_state() {
        let mut s = signed_in();
        assert_eq!(texts(&s, false), [t("banners.offline")]);
        assert_eq!(button(&s), Some(BannerAction::Reconnect));
        s.apply(ClientEvent::Connection(ConnectionState::Reconnecting {
            attempt: 2,
            retry_at: Timestamp::from_millis(104_200),
        }));
        assert_eq!(texts(&s, false), ["Reconnecting in 5s…"]);
        assert_eq!(button(&s), Some(BannerAction::Reconnect));
        s.apply(ClientEvent::Connection(ConnectionState::Reconnecting {
            attempt: 2,
            retry_at: NOW,
        }));
        assert_eq!(texts(&s, false), ["Reconnecting…"]);
        s.apply(ClientEvent::Connection(ConnectionState::Online));
        assert!(texts(&s, false).is_empty());
        s.apply(ClientEvent::Error {
            message: "boom".into(),
        });
        assert_eq!(texts(&s, false), ["boom"]);
        assert_eq!(
            banners(&s, false, NOW)[0].close.map(|c| c.0),
            Some(BannerAction::DismissError)
        );
        s.dismiss_error();
        s.apply(ClientEvent::Terminated {
            reason: "taken over".into(),
        });
        // The reason shows once, in the "Disconnected" banner, with a way back.
        assert_eq!(texts(&s, false), ["Disconnected: taken over"]);
        assert_eq!(button(&s), Some(BannerAction::Reconnect));
        assert_eq!(texts(&s, true), ["The client stopped. Restart zalor."]);
        // An expired session has its own prompt; no "Offline / Reconnect" strip beside it.
        let mut e = State::new();
        e.apply(ClientEvent::LoggedIn(zalor_model::Account {
            user_id: zalor_model::UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        e.apply(ClientEvent::Connection(ConnectionState::Online));
        e.apply(ClientEvent::SessionExpired);
        assert!(texts(&e, false).is_empty());
        s.apply(ClientEvent::SyncProgress(SyncStatus {
            phase: SyncPhase::NeedsPhone,
            text: "Confirm on your phone".into(),
        }));
        let sync = banners(&s, false, NOW).pop().unwrap();
        assert_eq!(sync.text, "Confirm on your phone");
        assert_eq!(sync.close.map(|c| c.0), Some(BannerAction::CancelSync));
    }

    /// The banners are their own rows: they never cover the chat list's search row, at any width.
    #[test]
    fn banners_stay_clear_of_the_search_row() {
        for width in [230.0_f32, 300.0, 400.0] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            theme::apply(&ctx);
            let state = signed_in();
            let mut list = crate::chat_list::ChatList::default();
            let mut banner_rect = Rect::NOTHING;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(8, 12))
                        .show(ui, |ui| {
                            let top = ui.cursor().min.y;
                            show(ui, &state, false);
                            banner_rect = Rect::from_min_max(
                                Pos2::new(ui.min_rect().min.x, top),
                                Pos2::new(ui.min_rect().max.x, ui.cursor().min.y),
                            );
                            list.show(ui, &state);
                        });
                });
                out.textures_delta.clear();
            }
            let header = list.header_rect();
            assert!(banner_rect.height() > 30.0, "no banner drawn");
            assert!(
                !banner_rect.intersects(header),
                "banner {banner_rect:?} overlaps search row {header:?} at width {width}"
            );
            assert!(banner_rect.max.y <= header.min.y);
        }
    }
}
