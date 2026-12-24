//! The account and settings dialogs (docs/ui-reference.md §2 S5/S6, §5 step 11), in the shared
//! [`modal`] frame.

use crate::i18n::{t, tf};
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Ui, Vec2, vec2,
};
use zalor_model::{State, SyncPhase};

use crate::app_prefs::AppPrefs;
use crate::backup_ui::{BackupRequest, BackupStatus};
use crate::settings_ui::SettingsState;
use crate::{avatar, brand, icons, modal, theme};

/// The open dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Account,
    Settings(Page),
    /// The keyboard shortcut list (Ctrl+/).
    Shortcuts,
}

/// The settings pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    General,
    Notifications,
    /// Seen status, online status, birthday, who can message or call, search sources, blocks.
    Privacy,
    Shortcuts,
    /// Microphone, speaker and camera for calls and voice messages.
    Calls,
    /// Where files are saved, auto-download, usage and clean-up.
    Storage,
    /// Sync from the phone, Zalo PC backup import, zalor's own export and restore.
    Sync,
    About,
}

/// What the user asked for in a dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogAction {
    Logout,
    StartSync,
    CancelSync,
    DismissSync,
    Backup(BackupRequest),
    /// A storage job (scan, clear cache, delete chat data, remove other accounts' data).
    Storage(crate::StorageJob),
    /// Ask for the privacy settings (the page is open and they are not loaded).
    PrivacyLoad,
    /// Ask for the block list.
    PrivacyLoadBlocked,
    /// Change a privacy setting.
    PrivacySet(zalor_model::PrivacyKey, i64),
    /// Take someone off the block list.
    PrivacyUnblock(zalor_model::UserId),
    /// Put someone on the block list.
    PrivacyBlock(zalor_model::UserId),
    /// Look a phone number up, to block whoever has it.
    PrivacyFind(String),
    /// Load the account security state, or a change the user confirmed.
    Security(zalor_model::SecurityCommand),
    /// Gives up on the two-step code.
    SecurityDismiss,
    /// Online or busy (the account dialog's status row).
    SetUserMode(zalor_model::UserMode),
    /// Closes the account dialog for the profile editor, which was asked for already.
    EditProfile,
    /// ... for the avatar picker.
    ChangeAvatar,
}

/// What the dialogs edit and show besides the model: the app preferences, the backup job's
/// status and the pages' own state.
pub struct DialogContext<'a> {
    pub prefs: &'a mut AppPrefs,
    pub backup: &'a BackupStatus,
    pub storage: &'a crate::StorageStatus,
    pub(crate) page: &'a mut SettingsState,
}

/// Shows `dialog`, if any. Closing it sets `dialog` to `None`.
pub fn show(
    ctx: &Context,
    dialog: &mut Option<Dialog>,
    state: &State,
    extra: &mut DialogContext<'_>,
) -> Vec<DialogAction> {
    let mut actions = Vec::new();
    match *dialog {
        None => {}
        Some(Dialog::Account) => {
            let mut settings = false;
            let ((), closed) = modal::show_with(
                ctx,
                "zalor-account",
                t("account.title"),
                400.0,
                true,
                modal::Header::BarPlain,
                |ui| {
                    account(ui, state, &mut actions, &mut settings);
                },
            );
            if closed || !actions.is_empty() {
                *dialog = None;
            }
            if settings {
                *dialog = Some(Dialog::Settings(Page::General));
            }
        }
        Some(Dialog::Shortcuts) => {
            let ((), closed) = modal::show(
                ctx,
                "zalor-shortcuts",
                t("shortcuts.title"),
                480.0,
                true,
                |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, crate::settings_ui::shortcut_list);
                },
            );
            if closed {
                *dialog = None;
            }
        }
        Some(Dialog::Settings(mut page)) => {
            let ((), closed) = modal::show_with(
                ctx,
                "zalor-settings",
                t("rail.settings"),
                SETTINGS_WIDTH,
                true,
                modal::Header::Hidden,
                |ui| {
                    settings(ui, state, &mut page, extra, &mut actions);
                },
            );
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
        ui.label(t("account.not_signed_in"));
        return;
    };
    let width = ui.available_width();
    // The cover, then the strip the avatar overhangs: the avatar's top 15 px sit on the cover.
    let (strip, _) = ui.allocate_exact_size(vec2(width, COVER_HEIGHT + 80.0), Sense::hover());
    let cover = strip.with_max_y(strip.min.y + COVER_HEIGHT);
    match &state.my_profile().profile().cover_url {
        Some(url) => {
            crate::profile_media_ui::paint_cover_picture(ui, state, cover, url);
            if ui
                .interact(cover, ui.scope_id().with("account-cover"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(t("profile.view_cover"))
                .clicked()
            {
                crate::profile_media_ui::view(ui.ctx(), url, "zalo-cover.jpg");
                actions.push(DialogAction::EditProfile);
            }
        }
        None => brand::paint_gradient(ui.painter(), cover),
    }
    let center = Pos2::new(
        strip.min.x + 16.0 + AVATAR / 2.0,
        cover.max.y + AVATAR / 2.0 - 15.0,
    );
    ui.painter()
        .circle_filled(center, AVATAR / 2.0 + 3.0, p.surface);
    avatar::show(
        ui,
        state,
        center,
        AVATAR,
        (&account.display_name, account.user_id.as_str()),
        account.avatar_url.as_deref(),
    );
    if camera_badge(ui, center + vec2(24.0, 23.0)) {
        crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::ChangeAvatar);
        actions.push(DialogAction::ChangeAvatar);
    }
    ui.painter().text(
        Pos2::new(center.x + AVATAR / 2.0 + 16.0, cover.max.y + 30.0),
        Align2::LEFT_CENTER,
        &account.display_name,
        theme::semibold(18.0),
        p.text,
    );
    let (band, _) = ui.allocate_exact_size(vec2(width, 8.0), Sense::hover());
    ui.painter().rect_filled(band, 0.0, p.page_bg);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(
                RichText::new(t("account.personal_info"))
                    .font(theme::semibold(15.0))
                    .color(p.text),
            );
            field(
                ui,
                t("account.phone"),
                account.phone.as_deref().unwrap_or(t("account.not_shared")),
            );
            field(ui, t("account.user_id"), account.user_id.as_str());
            profile_fields(ui, state, actions);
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
            .add(button(
                format!("{} {}", icons::GEAR_SIX, t("rail.settings")),
                p.text,
            ))
            .clicked()
        {
            *settings = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if ui
                .add(button(
                    format!("{} {}", icons::SIGN_OUT, t("account.log_out")),
                    p.error,
                ))
                .clicked()
            {
                actions.push(DialogAction::Logout);
            }
        });
    });
}

/// The cover's height, and the avatar's diameter, in the account modal.
const COVER_HEIGHT: f32 = 171.0;
const AVATAR: f32 = 80.0;

/// Phosphor "camera".
const CAMERA: &str = "\u{E10E}";

/// The small camera at the avatar's corner: opens the avatar picker. Returns whether it was
/// clicked.
fn camera_badge(ui: &mut Ui, center: Pos2) -> bool {
    let p = theme::palette(ui);
    let rect = Rect::from_center_size(center, Vec2::splat(30.0));
    let response = ui
        .interact(rect, ui.scope_id().with("account-camera"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("myprofile.avatar_title"));
    let fill = if response.hovered() {
        p.row_hover
    } else {
        p.surface
    };
    ui.painter()
        .circle(center, 13.0, fill, egui::Stroke::new(1.0, p.divider));
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        CAMERA,
        FontId::proportional(20.0),
        p.text_secondary,
    );
    response.clicked()
}

/// The account's own fields below the phone and id: gender, birthday, the online / busy switch
/// and the way into the profile editor.
fn profile_fields(ui: &mut Ui, state: &State, actions: &mut Vec<DialogAction>) {
    let mine = state.my_profile().profile();
    let gender = match mine.gender {
        Some(zalor_model::Gender::Male) => t("myprofile.male"),
        Some(zalor_model::Gender::Female) => t("myprofile.female"),
        None => t("myprofile.not_set"),
    };
    field(ui, t("myprofile.gender"), gender);
    let birthday = mine
        .birthday
        .map_or_else(|| t("myprofile.not_set").to_owned(), |b| b.text());
    field(ui, t("myprofile.birthday"), &birthday);
    if !mine.username.is_empty() {
        field(ui, t("profile.username"), &mine.username);
    }
    if ui.link(t("myprofile.old_pictures")).clicked() {
        crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::AvatarHistory);
        actions.push(DialogAction::EditProfile);
    }
    if let Some(mode) = crate::my_profile_ui::mode_picker(ui, state) {
        actions.push(DialogAction::SetUserMode(mode));
    }
    if ui.link(t("myprofile.edit")).clicked() {
        crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::EditProfile);
        actions.push(DialogAction::EditProfile);
    }
    if ui.link(t("catalog.title")).clicked() {
        crate::catalog_ui::request(ui.ctx());
        // Closes this dialog, as the editor's link does.
        actions.push(DialogAction::EditProfile);
    }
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

/// The settings modal: 800 wide and up to 800 tall, within the window.
const SETTINGS_WIDTH: f32 = 800.0;
const SETTINGS_HEIGHT: f32 = 800.0;
/// The sidebar's width, its rows' height and gap, and where they start below the title.
const SIDEBAR_WIDTH: f32 = 228.0;
const NAV_ROW_HEIGHT: f32 = 40.0;
const NAV_ROW_GAP: f32 = 4.0;
/// Between two tabs of the stacked settings.
const TAB_GAP: f32 = 6.0;
const NAV_TOP: f32 = 60.0;

#[expect(
    clippy::too_many_lines,
    reason = "the frame, the nav and the page, in order"
)]
fn settings(
    ui: &mut Ui,
    state: &State,
    page: &mut Page,
    extra: &mut DialogContext<'_>,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    // Room for most of the window, within limits; the page scrolls inside it.
    let height = (ui.ctx().content_rect().height() - 24.0).clamp(320.0, SETTINGS_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let stacked = rect.width() < STACKED_SETTINGS;
    // The title sits at the top of the sidebar; in the stacked layout it has its own row and the
    // tabs follow it.
    let title_at = rect.min + vec2(16.0, 30.0);
    let pages = [
        (icons::GEAR_SIX, t("settings.page_general"), Page::General),
        (
            icons::BELL,
            t("settings.page_notifications"),
            Page::Notifications,
        ),
        (icons::LOCK, t("settings.page_privacy"), Page::Privacy),
        (
            icons::LIGHTNING,
            t("settings.page_shortcuts"),
            Page::Shortcuts,
        ),
        (icons::PHONE, t("settings.page_calls"), Page::Calls),
        (icons::FOLDER, t("settings.page_storage"), Page::Storage),
        (icons::ARROW_CLOCKWISE, t("settings.page_sync"), Page::Sync),
        (icons::INFO, t("settings.page_about"), Page::About),
    ];
    // Stacked, the tabs take as wide as their names and wrap onto as many rows as that needs.
    let tab_widths: Vec<f32> = pages
        .iter()
        .map(|(_, label, _)| {
            let galley =
                ui.painter()
                    .layout_no_wrap((*label).to_owned(), theme::regular(14.0), p.text);
            galley.size().x + 46.0
        })
        .collect();
    let (side, content) = if stacked {
        let room = rect.width() - 2.0 * 8.0;
        let (mut rows, mut used) = (1.0_f32, 0.0_f32);
        for w in &tab_widths {
            if used > 0.0 && used + TAB_GAP + w > room {
                rows += 1.0;
                used = *w;
            } else {
                used += if used > 0.0 { TAB_GAP + w } else { *w };
            }
        }
        let tabs = rows * NAV_ROW_HEIGHT + (rows - 1.0) * NAV_ROW_GAP;
        let side = Rect::from_min_size(rect.min, vec2(rect.width(), 52.0 + tabs + 4.0));
        (
            side,
            Rect::from_min_max(Pos2::new(rect.min.x, side.max.y), rect.max),
        )
    } else {
        let side = Rect::from_min_size(rect.min, vec2(SIDEBAR_WIDTH, height));
        (
            side,
            Rect::from_min_max(Pos2::new(side.max.x, rect.min.y), rect.max),
        )
    };
    ui.painter().rect_filled(
        content,
        CornerRadius {
            ne: if stacked { 0 } else { 8 },
            se: 8,
            ..CornerRadius::ZERO
        },
        p.page_bg,
    );
    ui.painter().text(
        title_at,
        Align2::LEFT_CENTER,
        t("rail.settings"),
        theme::semibold(17.0),
        p.text,
    );
    if !stacked {
        ui.painter()
            .vline(side.max.x - 0.5, side.y_range(), (1.0, p.divider));
    }

    let layout = if stacked {
        egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    let nav_area = if stacked {
        Rect::from_min_max(
            Pos2::new(side.min.x + 8.0, side.min.y + 52.0),
            Pos2::new(side.max.x - 8.0, side.max.y),
        )
    } else {
        Rect::from_min_max(
            Pos2::new(side.min.x + 8.0, side.min.y + NAV_TOP),
            Pos2::new(side.max.x - 8.0, side.max.y),
        )
    };
    let mut nav = ui.new_child(egui::UiBuilder::new().max_rect(nav_area).layout(layout));
    // Rows 40 tall, 4 apart (tabs side by side when stacked).
    nav.spacing_mut().item_spacing = if stacked {
        vec2(TAB_GAP, NAV_ROW_GAP)
    } else {
        vec2(0.0, NAV_ROW_GAP)
    };
    let column_width = nav.available_width();
    for ((icon, label, target), tab_width) in pages.into_iter().zip(tab_widths) {
        let width = if stacked { tab_width } else { column_width };
        let (row, response) = nav.allocate_exact_size(vec2(width, NAV_ROW_HEIGHT), Sense::click());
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
    }

    // The page starts below the × (top-right) and leaves 12 px at the sides, like the cards'
    // own gutter in the official client.
    let body_area = if stacked {
        content.shrink(12.0)
    } else {
        Rect::from_min_max(
            Pos2::new(content.min.x + 12.0, content.min.y + 71.0),
            Pos2::new(content.max.x - 12.0, content.max.y),
        )
    };
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(body_area));
    body.spacing_mut().item_spacing.y = 8.0;
    egui::ScrollArea::vertical()
        .id_salt("zalor-settings-page")
        .auto_shrink([false, false])
        .show(&mut body, |body| match page {
            Page::General => {
                crate::settings_ui::general(body, extra.prefs, state, actions);
            }
            Page::Notifications => {
                crate::settings_ui::notifications(body, extra.prefs, state, extra.page);
            }
            Page::Privacy => {
                crate::privacy_ui::privacy(body, state, &mut extra.page.privacy, actions);
                crate::account_security_ui::show(body, state, &mut extra.page.security, actions);
            }
            Page::Shortcuts => {
                crate::settings_ui::shortcuts_page(body, extra.prefs, extra.page);
            }
            Page::Calls => crate::call_devices_ui::calls_page(body, &mut extra.page.calls),
            Page::Storage => crate::storage_ui::storage_page(
                body,
                extra.prefs,
                extra.storage,
                state,
                &mut extra.page.storage,
                actions,
            ),
            Page::Sync => {
                sync(body, state, extra.prefs, actions);
                crate::settings_ui::backup(body, extra.backup, extra.page, actions);
            }
            Page::About => about(body),
        });
}

/// A white card of rows on the settings page.
pub(crate) fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui);
    ui.label(
        RichText::new(title)
            .font(theme::semibold(15.0))
            .color(p.text),
    );
    ui.add_space(5.0);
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

/// The UI zoom: smaller, the percentage (click resets), larger. Ctrl +, Ctrl - and Ctrl 0 do
/// the same anywhere.
pub(crate) fn zoom_row(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(t("settings.zoom"))
            .on_hover_text(t("settings.zoom_tip"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let zoom = ui.ctx().zoom_factor();
            let mut next = zoom;
            if ui.button("+").on_hover_text(t("zoom.in")).clicked() {
                next = crate::layout::zoom_step(zoom, 1);
            }
            if ui
                .add(egui::Button::new(format!("{:.0} %", zoom * 100.0)).min_size(vec2(56.0, 0.0)))
                .on_hover_text(t("zoom.reset"))
                .clicked()
            {
                next = 1.0;
            }
            if ui.button("−").on_hover_text(t("zoom.out")).clicked() {
                next = crate::layout::zoom_step(zoom, -1);
            }
            if (next - zoom).abs() > f32::EPSILON {
                ui.ctx().set_zoom_factor(next);
            }
        });
    });
}

fn sync(
    ui: &mut Ui,
    state: &State,
    prefs: &mut crate::app_prefs::AppPrefs,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    card(ui, t("conv.sync_phone"), |ui| {
        ui.label(RichText::new(t("sync.desc")).color(p.text_secondary));
        ui.add_space(6.0);
        crate::settings_ui::switch(
            ui,
            &mut prefs.sync_suggest,
            t("settings.sync_suggest"),
            Some(t("settings.sync_suggest_hint")),
            true,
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
                    if ui.button(t("common.cancel")).clicked() {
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
                        if ui.small_button(t("common.dismiss")).clicked() {
                            actions.push(DialogAction::DismissSync);
                        }
                    });
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new(t("conv.sync_phone")).color(p.on_primary))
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
    card(ui, t("about.title"), |ui| {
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
                    RichText::new(tf("about.version", &[("v", env!("CARGO_PKG_VERSION"))]))
                        .color(p.text_secondary),
                );
                ui.label(RichText::new(t("about.desc")).color(p.text_secondary));
                ui.label(
                    RichText::new(t("about.licence"))
                        .size(12.0)
                        .color(p.text_secondary),
                );
            });
        });
    });
}
