//! Status strips at the top of the chat-list column (docs/ui-reference.md §2 S2):
//! the connection when it is not online (with a "Reconnect now" button and the countdown to the
//! next retry), a stopped client, the last error, and the progress of "sync messages from phone".
//! They replace the old top status bar.

use crate::i18n::{t, tf};
use crate::time_fmt::Duration;

use egui::{Align2, Color32, CornerRadius, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::maintenance::MaintenancePhase;
use zalor_model::{ConnectionState, State, SyncPhase, SyncStatus, Timestamp};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::tokens::{radius, size, space, text};
use crate::{icons, input_mode, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerAction {
    /// [`zalor_model::Command::Reconnect`].
    Reconnect,
    DismissError,
    CancelSync,
    DismissSync,
    DismissInfo,
    /// [`State::dismiss_unshown`].
    DismissUnshown,
    /// The unsent messages, while no chat is open. [`show`] opens them itself.
    ViewOutbox,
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
    /// The text says what to do and cannot be read anywhere else: up to [`WHOLE_ROWS`] rows
    /// instead of [`ROWS`], as a finger has no hover text.
    whole: bool,
}

const ROWS: usize = 3;
const WHOLE_ROWS: usize = 12;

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
    let (day, end_day) = (
        crate::locale_fmt::date(&start),
        crate::locale_fmt::date(&end),
    );
    let (from, to) = (
        crate::locale_fmt::clock(&start),
        crate::locale_fmt::clock(&end),
    );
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
        whole: false,
    })
}

fn sync_banner(sync: &SyncStatus) -> Banner {
    let active = sync.is_active();
    Banner {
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
        whole: sync.phase == SyncPhase::Failed,
    }
}

/// Messages that could not be shown, and set-aside ones that could not be kept.
fn unshown_banner(count: u32, lost: u32) -> Banner {
    let mut parts = Vec::new();
    match count {
        0 => {}
        1 => parts.push(t("banners.unshown_one").to_owned()),
        n => parts.push(tf("banners.unshown", &[("n", &n.to_string())])),
    }
    if lost > 0 {
        parts.push(tf("banners.unshown_lost", &[("n", &lost.to_string())]));
    }
    let text = parts.join(" ");
    Banner {
        icon: Some(icons::WARNING_CIRCLE),
        text: text.clone(),
        hover: Some(text),
        tone: Tone::Warn,
        button: None,
        close: Some((BannerAction::DismissUnshown, t("common.dismiss"))),
        whole: true,
    }
}

/// With no chat open, what waits for chats that are gone is offered here.
fn queue_banner(state: &State) -> Option<Banner> {
    if state.active().is_some() || state.account().is_none() {
        return None;
    }
    Some(Banner {
        icon: Some(icons::WARNING_CIRCLE),
        text: crate::composer::waiting_words(state)?,
        hover: None,
        tone: Tone::Normal,
        button: Some((BannerAction::ViewOutbox, t("outbox.view"))),
        close: None,
        whole: false,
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
            whole: false,
        });
    } else if let Some(reason) = state.terminated() {
        out.push(Banner {
            icon: Some(icons::WIFI_SLASH),
            text: tf(
                "banners.disconnected",
                &[("reason", &crate::system_line::message(reason))],
            ),
            hover: Some(crate::system_line::message(reason)),
            tone: Tone::Error,
            button: Some((BannerAction::Reconnect, t("banners.reconnect"))),
            close: None,
            whole: false,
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
                whole: false,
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
                whole: false,
            }),
            ConnectionState::Offline if !state.connection_reported() => {}
            ConnectionState::Offline => out.push(Banner {
                icon: Some(icons::WIFI_SLASH),
                text: t("banners.offline").into(),
                hover: Some(t("banners.offline").into()),
                tone: Tone::Warn,
                button: Some((BannerAction::Reconnect, t("banners.reconnect"))),
                close: None,
                whole: false,
            }),
        }
    }
    out.extend(queue_banner(state));
    out.extend(maintenance_banner(state, now));
    if let Some(error) = state.last_error()
        && state.terminated() != Some(error)
    {
        out.push(Banner {
            icon: Some(icons::WARNING_CIRCLE),
            text: crate::system_line::message(error),
            hover: Some(crate::system_line::message(error)),
            tone: Tone::Warn,
            button: None,
            close: Some((BannerAction::DismissError, t("common.dismiss"))),
            // Why a stored sign-in was not used is shown on the sign-in screen.
            whole: state.account().is_none(),
        });
    }
    if let Some(info) = state.info() {
        out.push(Banner {
            icon: Some(icons::CHECK),
            text: crate::system_line::message(info),
            hover: Some(crate::system_line::message(info)),
            tone: Tone::Normal,
            button: None,
            close: Some((BannerAction::DismissInfo, t("common.dismiss"))),
            whole: false,
        });
    }
    if let Some((count, lost)) = state.unshown() {
        out.push(unshown_banner(count, lost));
    }
    out.extend(state.sync_status().map(sync_banner));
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
    // The composer's line then leaves the connection to this one.
    let connection = match state.connection() {
        ConnectionState::Online => false,
        ConnectionState::Offline => state.connection_reported(),
        ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => true,
    };
    if connection && state.account().is_some() && !state.session_expired() {
        crate::composer::connection_said(ui.ctx());
    }
    for banner in banners(state, client_gone, now()) {
        if let Some(a) = draw(ui, &banner) {
            if a == BannerAction::ViewOutbox {
                crate::composer::open_alone(ui.ctx());
            } else {
                action = Some(a);
            }
        }
        ui.add_space(space::S);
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
        whole: false,
    };
    let action = draw(ui, &banner);
    ui.add_space(space::S);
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
        whole: false,
    };
    let action = draw(ui, &banner);
    ui.add_space(space::S);
    action
}

fn now() -> Timestamp {
    let ms = crate::time_fmt::SystemTime::now()
        .duration_since(crate::time_fmt::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// Room left of the text for the icon, and the least the text keeps beside a button before the
/// button goes under it.
const TEXT_LEFT: f32 = 30.0;
const MIN_TEXT: f32 = 120.0;
/// The close button with a mouse.
const CLOSE: f32 = 22.0;

/// The width [`Button::text`] takes for `label`.
fn button_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        theme::semibold(text::SMALL),
        Color32::PLACEHOLDER,
    );
    (galley.size().x + 2.0 * ui.spacing().button_padding.x).max(input_mode::target(ui.ctx(), 0.0))
}

fn draw(ui: &mut Ui, banner: &Banner) -> Option<BannerAction> {
    let p = theme::palette(ui);
    let (fill, fg) = match banner.tone {
        Tone::Normal => (p.row_hover, p.text),
        Tone::Warn => (p.warn.gamma_multiply(0.15), p.text),
        Tone::Error => (p.error.gamma_multiply(0.15), p.error),
    };
    let width = ui.available_width();
    let row = input_mode::target(ui.ctx(), size::CONTROL);
    let close_room = if banner.close.is_some() {
        input_mode::target(ui.ctx(), CLOSE) + space::XS
    } else {
        space::M
    };
    let button_room = banner
        .button
        .map_or(0.0, |(_, label)| button_width(ui, label) + space::XS);
    let below = width - TEXT_LEFT - close_room - button_room < MIN_TEXT;
    let beside = if below { 0.0 } else { button_room };
    let mut job = egui::text::LayoutJob::simple(
        banner.text.clone(),
        theme::regular(text::SMALL),
        fg,
        (width - TEXT_LEFT - close_room - beside).max(20.0),
    );
    job.wrap.max_rows = if banner.whole { WHOLE_ROWS } else { ROWS };
    let galley = ui.painter().layout_job(job);
    let line = row.max(galley.size().y + space::L);
    let extra = if below && banner.button.is_some() {
        row
    } else {
        0.0
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, line + extra), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::CONTROL), fill);
    let top = Rect::from_min_size(rect.min, vec2(width, line));
    let icon_center = Pos2::new(rect.min.x + 16.0, top.center().y);
    if let Some(icon) = banner.icon {
        ui.painter().text(
            icon_center,
            Align2::CENTER_CENTER,
            icon,
            crate::theme::regular(text::SUBTITLE),
            fg,
        );
    } else {
        let spinner = Rect::from_center_size(icon_center, vec2(14.0, 14.0));
        egui::Spinner::new()
            .size(14.0)
            .color(fg)
            .paint_at(ui, spinner);
    }
    let text_at = Pos2::new(
        rect.min.x + TEXT_LEFT,
        top.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_at, galley, fg);
    if let Some(hover) = &banner.hover {
        response.on_hover_text(hover);
    }
    let mut clicked = None;
    if let Some((action, label)) = banner.button {
        let area = if below {
            Rect::from_min_max(Pos2::new(rect.min.x, top.max.y), rect.max)
        } else {
            top.with_max_x(rect.max.x - close_room)
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("banner-button", label, rect.min.y.to_bits()))
                .max_rect(area)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if Button::text(label).show(&mut child).clicked() {
            clicked = Some(action);
        }
    }
    if let Some((action, hint)) = banner.close {
        let side = input_mode::target(ui.ctx(), CLOSE);
        let x = Rect::from_center_size(
            Pos2::new(rect.max.x - side / 2.0 - space::XS, top.center().y),
            vec2(side, side),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("banner-close", hint, rect.min.y.to_bits()))
                .max_rect(x),
        );
        if IconButton::new(icons::X, hint)
            .size(CLOSE)
            .color(Some(p.text_secondary))
            .show(&mut child)
            .clicked()
        {
            clicked = clicked.or(Some(action));
        }
    }
    clicked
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
    fn a_message_that_cannot_be_shown_is_said() {
        let mut s = signed_in();
        s.apply(ClientEvent::Connection(ConnectionState::Online));
        s.apply(ClientEvent::HistoryLoaded {
            conv: zalor_model::ConvId::new("u:1"),
            messages: vec![zalor_model::IncomingMessage {
                server_id: zalor_model::MsgId::new("1"),
                local_id: None,
                sender: UserId::new("u1"),
                ts: NOW,
                body: zalor_model::MessageBody::Text(zalor_model::PANIC_SEAM.into()),
                reactions: zalor_model::Reactions::default(),
            }],
            has_older: false,
        });
        assert_eq!(texts(&s, false), [t("banners.unshown_one")]);
        s.note_unkept(3);
        let both = format!(
            "{} {}",
            t("banners.unshown_one"),
            tf("banners.unshown_lost", &[("n", "3")])
        );
        assert_eq!(texts(&s, false), [both]);
        s.dismiss_unshown();
        assert!(texts(&s, false).is_empty());
    }

    #[test]
    fn banners_follow_the_state() {
        let mut s = signed_in();
        // Nothing is known yet: not "no internet".
        assert!(texts(&s, false).is_empty());
        s.apply(ClientEvent::Connection(ConnectionState::Offline));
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
            let mut state = signed_in();
            state.apply(ClientEvent::Connection(ConnectionState::Offline));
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
