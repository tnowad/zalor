//! The account and settings dialogs (docs/ui-reference.md §2 S5/S6, §5 step 11), in the shared
//! [`modal`] frame.

use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Pos2, Rect, RichText, Sense, ThemePreference,
    Ui, Vec2, vec2,
};
use zalor_model::{State, SyncPhase};

use crate::{avatar, brand, icons, modal, theme};

/// The open dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Account,
    Settings(Page),
}

/// The settings pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    General,
    Sync,
    About,
}

/// What the user asked for in a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogAction {
    Logout,
    StartSync,
    CancelSync,
    DismissSync,
}

/// Shows `dialog`, if any. Closing it sets `dialog` to `None`.
pub fn show(ctx: &Context, dialog: &mut Option<Dialog>, state: &State) -> Vec<DialogAction> {
    let mut actions = Vec::new();
    match *dialog {
        None => {}
        Some(Dialog::Account) => {
            let mut settings = false;
            let ((), closed) = modal::show(ctx, "zalor-account", "Account", 400.0, true, |ui| {
                account(ui, state, &mut actions, &mut settings);
            });
            if closed || !actions.is_empty() {
                *dialog = None;
            }
            if settings {
                *dialog = Some(Dialog::Settings(Page::General));
            }
        }
        Some(Dialog::Settings(mut page)) => {
            let ((), closed) = modal::show(ctx, "zalor-settings", "Settings", 720.0, true, |ui| {
                settings(ui, state, &mut page, &mut actions);
            });
            *dialog = (!closed && !actions.contains(&DialogAction::Logout))
                .then_some(Dialog::Settings(page));
        }
    }
    actions
}

/// What the expired-session prompt shows.
pub const SESSION_EXPIRED_TEXT: &str = "Your session has expired. Please log in again.";

/// The prompt that replaces everything else when the server ended the session
/// ([`State::session_expired`]): not closable, one button. Returns whether "Log in" was clicked.
pub fn session_expired(ctx: &Context) -> bool {
    let (clicked, _) = modal::show(
        ctx,
        "zalor-session-expired",
        "Session expired",
        400.0,
        false,
        |ui| {
            let p = theme::palette(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 16))
                .show(ui, |ui| {
                    ui.label(RichText::new(SESSION_EXPIRED_TEXT).size(14.0).color(p.text));
                    ui.label(
                        RichText::new("Your chats stay on this computer.")
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                    ui.add_space(12.0);
                    ui.add(crate::login::primary_button("Log in")).clicked()
                })
                .inner
        },
    );
    clicked
}

fn account(ui: &mut Ui, state: &State, actions: &mut Vec<DialogAction>, settings: &mut bool) {
    let p = theme::palette(ui);
    let Some(account) = state.account() else {
        ui.label("Not signed in.");
        return;
    };
    let width = ui.available_width();
    let (cover, _) = ui.allocate_exact_size(vec2(width, 132.0), Sense::hover());
    brand::paint_gradient(ui.painter(), cover.with_max_y(cover.max.y - 36.0));
    let center = Pos2::new(cover.min.x + 16.0 + 36.0, cover.max.y - 36.0);
    ui.painter().circle_filled(center, 39.0, p.surface);
    avatar::show(
        ui,
        state,
        center,
        72.0,
        (&account.display_name, account.user_id.as_str()),
        account.avatar_url.as_deref(),
    );
    ui.painter().text(
        Pos2::new(center.x + 48.0, cover.max.y - 18.0),
        Align2::LEFT_CENTER,
        &account.display_name,
        theme::semibold(18.0),
        p.text,
    );
    ui.add_space(12.0);
    let (band, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(band, 0.0, p.page_bg);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(
                RichText::new("Personal info")
                    .font(theme::semibold(15.0))
                    .color(p.text),
            );
            field(
                ui,
                "Phone",
                account.phone.as_deref().unwrap_or("Not shared"),
            );
            field(ui, "User id", account.user_id.as_str());
            ui.label(
                RichText::new("Change your profile in the Zalo app on your phone.")
                    .size(12.0)
                    .color(p.text_secondary),
            );
        });
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().min.y, (1.0, p.divider));
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let button = |text: String, color: Color32| {
            egui::Button::new(RichText::new(text).color(color))
                .frame_when_inactive(false)
                .min_size(vec2(0.0, 40.0))
        };
        if ui
            .add(button(format!("{} Settings", icons::GEAR_SIX), p.text))
            .clicked()
        {
            *settings = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if ui
                .add(button(format!("{} Log out", icons::SIGN_OUT), p.error))
                .clicked()
            {
                actions.push(DialogAction::Logout);
            }
        });
    });
}

fn field(ui: &mut Ui, label: &str, value: &str) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(100.0, 18.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(100.0);
                ui.label(RichText::new(label).color(p.text_secondary));
            },
        );
        ui.label(RichText::new(value).color(p.text));
    });
}

/// Below this modal width the settings nav is a row of tabs above the page instead of a column
/// beside it.
const STACKED_SETTINGS: f32 = 520.0;

fn settings(ui: &mut Ui, state: &State, page: &mut Page, actions: &mut Vec<DialogAction>) {
    let p = theme::palette(ui);
    let height = 480.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let stacked = rect.width() < STACKED_SETTINGS;
    let (side, content) = if stacked {
        let side = Rect::from_min_size(rect.min, vec2(rect.width(), 52.0));
        (
            side,
            Rect::from_min_max(Pos2::new(rect.min.x, side.max.y), rect.max),
        )
    } else {
        let side = Rect::from_min_size(rect.min, vec2(200.0, height));
        (
            side,
            Rect::from_min_max(Pos2::new(side.max.x, rect.min.y), rect.max),
        )
    };
    ui.painter().rect_filled(
        content,
        CornerRadius {
            se: 8,
            ..CornerRadius::ZERO
        },
        p.page_bg,
    );

    let layout = if stacked {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    let mut nav = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(side.shrink(8.0))
            .layout(layout),
    );
    let pages = [
        (icons::GEAR_SIX, "General", Page::General),
        (icons::ARROW_CLOCKWISE, "Sync", Page::Sync),
        (icons::INFO, "About", Page::About),
    ];
    #[expect(clippy::cast_precision_loss, reason = "three pages")]
    let tab_width = if stacked {
        (nav.available_width() - 12.0 * (pages.len() - 1) as f32) / pages.len() as f32
    } else {
        nav.available_width()
    };
    for (icon, label, target) in pages {
        let (row, response) = nav.allocate_exact_size(vec2(tab_width, 36.0), Sense::click());
        if *page == target {
            nav.painter()
                .rect_filled(row, CornerRadius::same(6), p.row_selected);
        } else if response.hovered() {
            nav.painter()
                .rect_filled(row, CornerRadius::same(6), p.row_hover);
        }
        nav.painter().text(
            Pos2::new(row.min.x + 18.0, row.center().y),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(16.0),
            if *page == target {
                p.primary
            } else {
                p.text_secondary
            },
        );
        nav.painter().text(
            Pos2::new(row.min.x + 36.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            theme::regular(14.0),
            p.text,
        );
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *page = target;
        }
        nav.add_space(2.0);
    }

    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(content.shrink(16.0)));
    body.spacing_mut().item_spacing.y = 8.0;
    match page {
        Page::General => general(&mut body),
        Page::Sync => sync(&mut body, state, actions),
        Page::About => about(&mut body),
    }
}

/// A white card of rows on the settings page.
fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(title)
            .font(theme::semibold(15.0))
            .color(p.text),
    );
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    ui.add_space(8.0);
}

fn general(ui: &mut Ui) {
    card(ui, "Appearance", |ui| {
        zoom_row(ui);
        ui.horizontal(|ui| {
            ui.label("Theme");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut pref = ui.ctx().options(|o| o.theme_preference);
                let before = pref;
                for (value, label) in [
                    (ThemePreference::Dark, "Dark"),
                    (ThemePreference::Light, "Light"),
                    (ThemePreference::System, "System"),
                ] {
                    ui.selectable_value(&mut pref, value, label);
                }
                if pref != before {
                    ui.ctx().set_theme(pref);
                }
            });
        });
    });
    ui.label(
        RichText::new(
            "Notification and tray preferences are in the tray icon's menu. The theme lasts until \
             zalor quits; the zoom is remembered.",
        )
        .size(12.0)
        .color(theme::palette(ui).text_secondary),
    );
}

/// The UI zoom: smaller, the percentage (click resets), larger. Ctrl +, Ctrl - and Ctrl 0 do
/// the same anywhere.
fn zoom_row(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Zoom")
            .on_hover_text("Ctrl + and Ctrl − zoom, Ctrl 0 resets");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let zoom = ui.ctx().zoom_factor();
            let mut next = zoom;
            if ui.button("+").on_hover_text("Zoom in (Ctrl +)").clicked() {
                next = crate::layout::zoom_step(zoom, 1);
            }
            if ui
                .add(egui::Button::new(format!("{:.0} %", zoom * 100.0)).min_size(vec2(56.0, 0.0)))
                .on_hover_text("Reset (Ctrl 0)")
                .clicked()
            {
                next = 1.0;
            }
            if ui.button("−").on_hover_text("Zoom out (Ctrl −)").clicked() {
                next = crate::layout::zoom_step(zoom, -1);
            }
            if (next - zoom).abs() > f32::EPSILON {
                ui.ctx().set_zoom_factor(next);
            }
        });
    });
}

fn sync(ui: &mut Ui, state: &State, actions: &mut Vec<DialogAction>) {
    let p = theme::palette(ui);
    card(ui, "Sync messages from phone", |ui| {
        ui.label(
            RichText::new(
                "Copies your message history (1-1 chats too) from the Zalo app on your phone. \
                 The phone asks you to confirm.",
            )
            .color(p.text_secondary),
        );
        ui.add_space(6.0);
        match state.sync_status() {
            Some(s) if s.is_active() => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let text = RichText::new(&s.text);
                    if s.phase == SyncPhase::NeedsPhone {
                        ui.label(text.color(p.warn).strong());
                    } else {
                        ui.label(text);
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(DialogAction::CancelSync);
                    }
                });
            }
            other => {
                if let Some(s) = other {
                    ui.horizontal(|ui| {
                        let color = if s.phase == SyncPhase::Failed {
                            p.warn
                        } else {
                            p.text_secondary
                        };
                        ui.colored_label(color, &s.text);
                        if ui.small_button("Dismiss").clicked() {
                            actions.push(DialogAction::DismissSync);
                        }
                    });
                }
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Sync messages from phone").color(p.on_primary),
                        )
                        .fill(p.primary)
                        .min_size(vec2(0.0, 32.0)),
                    )
                    .clicked()
                {
                    actions.push(DialogAction::StartSync);
                }
            }
        }
    });
}

fn about(ui: &mut Ui) {
    let p = theme::palette(ui);
    card(ui, "About zalor", |ui| {
        ui.horizontal(|ui| {
            if let Some(icon) = brand::icon(ui.ctx()) {
                ui.add(egui::Image::new(&icon).fit_to_exact_size(Vec2::splat(64.0)));
            }
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("zalor")
                        .font(theme::semibold(18.0))
                        .color(p.text),
                );
                ui.label(
                    RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                        .color(p.text_secondary),
                );
                ui.label(
                    RichText::new(
                        "An unofficial native Zalo client. Not affiliated with Zalo or VNG.",
                    )
                    .color(p.text_secondary),
                );
                ui.label(
                    RichText::new(
                        "BSD-3-Clause. Fonts: Inter (SIL OFL 1.1); icons: Phosphor (MIT).",
                    )
                    .size(12.0)
                    .color(p.text_secondary),
                );
            });
        });
    });
}
