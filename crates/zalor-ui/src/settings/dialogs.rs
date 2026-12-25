//! The account and settings dialogs (docs/ui-reference.md §2 S5/S6), in the shared
//! [`modal`] frame.

use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::scroll::finger_scroll;
use crate::components::section::card;
use crate::components::{loading, switch};
use crate::i18n::{t, tf};
use crate::tokens::pad;
use egui::{Align2, Context, CornerRadius, Id, Pos2, Rect, RichText, Sense, Ui, Vec2, vec2};
use zalor_model::{State, SyncPhase};

use crate::app_prefs::AppPrefs;
use crate::backup_ui::{BackupRequest, BackupStatus};
use crate::settings_ui::SettingsState;
use crate::tokens::{radius, space, text};
use crate::{avatar, brand, icons, input_mode, layout, modal, switcher, theme};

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
    /// Diagnostics, the live checks and what is new.
    Help,
    About,
}

/// What the user asked for in a dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogAction {
    Logout,
    /// Switch to, add or remove an account.
    Accounts(zalor_model::AccountsCommand),
    StartSync,
    CancelSync,
    DismissSync,
    Backup(BackupRequest),
    /// Close the settings and open "Export chat".
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "no export on the web")
    )]
    Export,
    /// Turn to another page of Settings (a link on a page). Done by the dialog itself.
    ShowPage(Page),
    /// A storage job (scan, clear cache, delete chat data, remove other accounts' data).
    Storage(crate::StorageJob),
    /// Ask for the privacy settings (the page is open and they are not loaded).
    PrivacyLoad,
    /// Ask for the block list.
    PrivacyLoadBlocked,
    /// Read the privacy settings again after a failure.
    PrivacyRetry,
    /// Read the block list again after a failure.
    PrivacyRetryBlocked,
    /// Change a privacy setting.
    PrivacySet(zalor_model::PrivacyKey, i64),
    /// Keep Official Accounts in the Media Box folder, or list them as ordinary chats.
    MediaBox(bool),
    /// "Check for updates" was pressed.
    CheckUpdates,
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
    /// The camera check's picture.
    pub video: &'a zalor_model::VideoFeed,
    /// Global shortcuts and new versions, where the platform has them.
    pub desktop: &'a crate::desktop_prefs::DesktopInfo,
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
            let (pressed, closed) = modal::show_form_with(
                ctx,
                "zalor-account",
                t("account.title"),
                400.0,
                true,
                modal::Header::BarPlain,
                &mut actions,
                |ui, actions| account(ui, state, actions),
                |ui, _| account_buttons(ui, state),
            );
            let settings = pressed == Some(Choice::Cancel);
            if pressed == Some(Choice::Confirm) {
                actions.push(DialogAction::Logout);
            }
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
                        .inner_margin(egui::Margin::same(pad::XL))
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

/// The button picked on the expired-session prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expired {
    LogIn,
    /// Go to another account; this one stays expired.
    Switch(zalor_model::AccountsCommand),
    /// Asks for the usual confirmation first.
    LogOut,
}

/// The prompt that replaces everything else when the server ended the session
/// ([`State::session_expired`]): not closable.
pub fn session_expired(ctx: &Context, state: &State) -> Option<Expired> {
    let (choice, _) = modal::show(
        ctx,
        "zalor-session-expired",
        t("expired_session.title"),
        400.0,
        false,
        |ui| {
            let p = theme::palette(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(pad::XL, pad::XL))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(t("expired_session.text"))
                            .size(crate::theme::scaled(text::BODY))
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(t("expired_session.kept"))
                            .size(crate::theme::scaled(text::CAPTION))
                            .color(p.text_secondary),
                    );
                    ui.add_space(space::L);
                    let log_in = Button::primary(t("expired_session.log_in")).full_width();
                    let mut choice = log_in.show(ui).clicked().then_some(Expired::LogIn);
                    ui.add_space(space::M);
                    let log_out = Button::secondary(t("account.log_out")).full_width();
                    if log_out.show(ui).clicked() {
                        choice = Some(Expired::LogOut);
                    }
                    ui.add_space(space::M);
                    if let Some(asked) = switcher::show(ui, state, switcher::Place::Plain) {
                        choice = Some(Expired::Switch(asked));
                    }
                    choice
                })
                .inner
        },
    );
    choice
}

fn account(ui: &mut Ui, state: &State, actions: &mut Vec<DialogAction>) {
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
            let shown = ui
                .interact(cover, ui.scope_id().with("account-cover"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(t("profile.view_cover"));
            crate::components::named(&shown, || t("profile.view_cover").to_owned());
            if shown.clicked() {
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
    let name_left = center.x + AVATAR / 2.0 + space::XL;
    let mut job = egui::text::LayoutJob::simple_singleline(
        account.display_name.clone(),
        theme::semibold(text::HEADLINE),
        p.text,
    );
    let room = (strip.max.x - space::XL - name_left).max(20.0);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let name = ui.painter().layout_job(job);
    let name_at = Pos2::new(name_left, cover.max.y + 30.0 - name.size().y / 2.0);
    ui.painter().galley(name_at, name, p.text);
    let (band, _) = ui.allocate_exact_size(vec2(width, 8.0), Sense::hover());
    ui.painter().rect_filled(band, 0.0, p.page_bg);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::XL, pad::L))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            ui.label(
                RichText::new(t("account.personal_info"))
                    .font(theme::semibold(text::SUBTITLE))
                    .color(p.text),
            );
            field(
                ui,
                t("account.phone"),
                account.phone.as_deref().unwrap_or(t("account.not_shared")),
            );
            field(ui, t("account.user_id"), account.user_id.as_str());
            profile_fields(ui, state, actions);
            ui.add_space(space::M);
            if let Some(asked) = switcher::show(ui, state, switcher::Place::Dialog) {
                actions.push(DialogAction::Accounts(asked));
            }
        });
}

/// Settings and Log out, under the account's fields. Log out confirms; the other button is
/// Settings.
fn account_buttons(ui: &mut Ui, state: &State) -> Option<Choice> {
    state.account()?;
    let p = theme::palette(ui);
    let settings = format!("{} {}", icons::GEAR_SIX, t("rail.settings"));
    let words = if state.other_accounts().is_empty() {
        "account.log_out"
    } else {
        "accounts.logout_this"
    };
    let log_out = format!("{} {}", icons::SIGN_OUT, t(words));
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().min.y, (1.0, p.divider));
    ui.add_space(space::M);
    Footer::new(&log_out)
        .danger()
        .cancel_label(&settings)
        .show(ui)
}

/// The cover's height, and the avatar's diameter, in the account modal.
const COVER_HEIGHT: f32 = 171.0;
const AVATAR: f32 = 80.0;
/// The camera button on the avatar's corner.
const CAMERA_SIDE: f32 = 28.0;

/// Phosphor "camera".
const CAMERA: &str = "\u{E10E}";

/// The small camera at the avatar's corner: opens the avatar picker. Returns whether it was
/// clicked.
fn camera_badge(ui: &mut Ui, center: Pos2) -> bool {
    let side = input_mode::target(ui.ctx(), CAMERA_SIDE);
    let rect = Rect::from_center_size(center, Vec2::splat(side));
    ui.put(
        rect,
        IconButton::new(CAMERA, t("myprofile.avatar_title"))
            .size(CAMERA_SIDE)
            .round(),
    )
    .clicked()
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
    if Button::text(t("myprofile.old_pictures")).show(ui).clicked() {
        crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::AvatarHistory);
        actions.push(DialogAction::EditProfile);
    }
    if let Some(mode) = crate::my_profile_ui::mode_picker(ui, state) {
        actions.push(DialogAction::SetUserMode(mode));
    }
    if Button::text(t("myprofile.edit")).show(ui).clicked() {
        crate::my_profile_ui::request(ui.ctx(), crate::my_profile_ui::Request::EditProfile);
        actions.push(DialogAction::EditProfile);
    }
    if Button::text(t("catalog.title")).show(ui).clicked() {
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
        ui.add(egui::Label::new(RichText::new(value).color(p.text)).wrap());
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
const NAV_TOP: f32 = 56.0;
/// The stacked layout's title row, which the × shares.
const TITLE_ROW: f32 = 52.0;

/// The pages in the order of the nav.
fn pages() -> [(Page, &'static str, &'static str); 9] {
    [
        (Page::General, icons::GEAR_SIX, t("settings.page_general")),
        (
            Page::Notifications,
            icons::BELL,
            t("settings.page_notifications"),
        ),
        (Page::Privacy, icons::LOCK, t("settings.page_privacy")),
        (
            Page::Shortcuts,
            icons::LIGHTNING,
            t("settings.page_shortcuts"),
        ),
        (Page::Calls, icons::PHONE, t("settings.page_calls")),
        (Page::Storage, icons::FOLDER, t("settings.page_storage")),
        (Page::Sync, icons::ARROW_CLOCKWISE, t("settings.page_sync")),
        (Page::Help, icons::INFO, t("settings.page_help")),
        (Page::About, icons::INFO, t("settings.page_about")),
    ]
}

fn settings(
    ui: &mut Ui,
    state: &State,
    page: &mut Page,
    extra: &mut DialogContext<'_>,
    actions: &mut Vec<DialogAction>,
) {
    let p = theme::palette(ui);
    // Room for most of the window, within limits; the page scrolls inside it.
    let screen = ui.ctx().content_rect();
    let margins = if layout::is_phone_dialog(screen.width()) {
        0.0
    } else {
        24.0
    };
    let height = (screen.height() - margins).clamp(320.0, SETTINGS_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let stacked = rect.width() < STACKED_SETTINGS;
    let (side, content) = if stacked {
        // The title, then a dropdown of the pages.
        let nav = input_mode::target(ui.ctx(), crate::tokens::size::CONTROL) + space::M;
        let side = Rect::from_min_size(rect.min, vec2(rect.width(), TITLE_ROW + nav));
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
            ne: if stacked { 0 } else { radius::CARD },
            se: radius::CARD,
            ..CornerRadius::ZERO
        },
        p.page_bg,
    );
    // The title sits at the top of the sidebar; stacked, it has its own row.
    ui.painter().text(
        rect.min + vec2(space::XL, 30.0),
        Align2::LEFT_CENTER,
        t("rail.settings"),
        theme::semibold(text::HEADLINE),
        p.text,
    );
    if !stacked {
        ui.painter()
            .vline(side.max.x - 0.5, side.y_range(), (1.0, p.divider));
    }
    nav(ui, side, stacked, page);

    // The page starts below the × (top-right) and leaves 12 px at the sides, like the cards'
    // own gutter in the official client.
    let body_area = if stacked {
        content.shrink(space::L)
    } else {
        Rect::from_min_max(
            Pos2::new(content.min.x + space::L, content.min.y + 56.0),
            Pos2::new(content.max.x - space::L, content.max.y),
        )
    };
    if !stacked {
        // The search, in the strip above the page, short of the ×.
        let strip = Rect::from_min_max(
            Pos2::new(content.min.x + space::L, content.min.y + space::L),
            Pos2::new(content.max.x - TITLE_ROW, content.min.y + 56.0),
        );
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(strip));
        crate::settings_search::field(&mut field, &mut extra.page.query);
    }
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(body_area));
    body.spacing_mut().item_spacing.y = space::M;
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("zalor-settings-body")
        .auto_shrink([false, false])
        .show(&mut body, |body| {
            if stacked {
                crate::settings_search::field(body, &mut extra.page.query);
            }
            if let Some(found) = crate::settings_search::results(body, &mut extra.page.query) {
                *page = found;
                return;
            }
            if !extra.page.query.trim().is_empty() {
                return;
            }
            page_body(body, state, *page, extra, actions);
            let mut turned = false;
            actions.retain(|action| match action {
                DialogAction::ShowPage(to) => {
                    *page = *to;
                    turned = true;
                    false
                }
                _ => true,
            });
            // A link may name a setting of the page it turns to.
            if !turned {
                crate::settings_search::arrived(body.ctx());
            }
        });
    finger_scroll(&body, &scrolled);
}

/// The cards of `page`.
fn page_body(
    body: &mut Ui,
    state: &State,
    page: Page,
    extra: &mut DialogContext<'_>,
    actions: &mut Vec<DialogAction>,
) {
    // A move is open only while its page is.
    if page != Page::Sync {
        extra.page.moving = crate::move_ui::Page::default();
    }
    match page {
        Page::General => {
            crate::settings_ui::general(body, extra.prefs, state, actions);
            crate::desktop_ui::shortcuts(body, extra.prefs, extra.desktop);
        }
        Page::Notifications => {
            crate::settings_ui::notifications(body, extra.prefs, state, extra.page);
            // Sounds are the desktop app's own.
            if extra.desktop.update.is_some() {
                crate::desktop_ui::sounds(body, extra.prefs);
            }
        }
        Page::Privacy => privacy_page(body, state, extra, actions),
        Page::Shortcuts => {
            crate::settings_ui::shortcuts_page(body, extra.prefs, extra.page);
        }
        Page::Calls => {
            crate::call_devices_ui::calls_page(body, &mut extra.page.calls, extra.video);
        }
        Page::Storage => {
            crate::storage_ui::storage_page(
                body,
                extra.prefs,
                extra.storage,
                state,
                &mut extra.page.storage,
                actions,
            );
            crate::ownerless::card(body, &mut extra.page.ownerless);
        }
        Page::Sync => {
            sync(body, state, extra.prefs, actions);
            crate::settings::auto_backup::show(body);
            crate::move_ui::show(body, &mut extra.page.moving, state, extra.prefs);
            // The Zalo PC import and the manual export need a file dialog.
            if cfg!(not(target_os = "android")) {
                crate::settings_ui::backup(body, extra.backup, extra.page, actions);
            }
        }
        Page::Help => crate::diagnostics::page::show(body, state, &mut extra.page.help),
        Page::About => about_page(body, extra, actions),
    }
}

/// The overview, Zalo's own settings, what leaves the device and what is kept on it.
fn privacy_page(
    body: &mut Ui,
    state: &State,
    extra: &mut DialogContext<'_>,
    actions: &mut Vec<DialogAction>,
) {
    // The block list is a page of its own.
    if extra.page.privacy.blocked {
        crate::privacy_ui::privacy(body, state, &mut extra.page.privacy, actions);
        return;
    }
    crate::privacy_hub::overview(body, state, extra.prefs, actions);
    // The page is very long on a phone: the rest shows as titles until pressed.
    let phone = crate::layout::is_phone_dialog(body.ctx().content_rect().width());
    crate::components::section::fold_cards(body.ctx(), phone);
    crate::privacy_hub::devices(body);
    crate::privacy_ui::privacy(body, state, &mut extra.page.privacy, actions);
    crate::account_security_ui::show(body, state, &mut extra.page.security, actions);
    let updater = extra.desktop.update.is_some();
    crate::privacy_hub::leaves(body, state, extra.prefs, updater, actions);
    let data = &mut extra.page.privacy.data;
    crate::privacy_hub::data(body, state, extra.storage, data, actions);
    crate::components::section::fold_cards(body.ctx(), false);
}

fn about_page(ui: &mut Ui, extra: &mut DialogContext<'_>, actions: &mut Vec<DialogAction>) {
    about(ui);
    if crate::desktop_ui::updates(ui, extra.prefs, extra.desktop) {
        actions.push(DialogAction::CheckUpdates);
    }
    #[cfg(debug_assertions)]
    crate::components::gallery::launcher(ui);
}

/// The choice of page: a column of rows beside the page, or a dropdown above it.
fn nav(ui: &mut Ui, side: Rect, stacked: bool, page: &mut Page) {
    let top = if stacked { TITLE_ROW } else { NAV_TOP };
    let area = Rect::from_min_max(
        Pos2::new(side.min.x + space::M, side.min.y + top),
        Pos2::new(side.max.x - space::M, side.max.y),
    );
    let mut nav = ui.new_child(egui::UiBuilder::new().max_rect(area));
    if stacked {
        let options = pages().map(|(page, _, label)| (page, label));
        Dropdown::new("zalor-settings-page", t("rail.settings"))
            .full_width()
            .show(&mut nav, &options, page);
        return;
    }
    nav.spacing_mut().item_spacing.y = 0.0;
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("zalor-settings-nav")
        .show(&mut nav, |ui| {
            for (target, icon, label) in pages() {
                let id = Id::NULL.with(("settings-nav", label));
                let row = ListRow::new(id, label).icon(icon).selected(*page == target);
                if row.show(ui).clicked() {
                    *page = target;
                }
            }
        });
    finger_scroll(&nav, &scrolled);
}

/// The UI zoom: smaller, the percentage (click resets), larger. Ctrl +, Ctrl - and Ctrl 0 do
/// the same anywhere.
pub(crate) fn zoom_row(ui: &mut Ui) {
    ui.horizontal(|ui| {
        // Set first, so the words are centred on the buttons.
        ui.set_min_height(input_mode::target(ui.ctx(), crate::tokens::size::CONTROL));
        ui.label(t("settings.zoom"))
            .on_hover_text(t("settings.zoom_tip"));
        let zoom = layout::user_zoom(ui.ctx());
        let mut next = zoom;
        if IconButton::new("−", t("zoom.out")).show(ui).clicked() {
            next = layout::zoom_step(zoom, -1);
        }
        let percent = format!(
            "{} %",
            crate::locale_fmt::decimal(f64::from(zoom * 100.0), 0)
        );
        if Button::text(&percent)
            .show(ui)
            .on_hover_text(t("zoom.reset"))
            .clicked()
        {
            next = 1.0;
        }
        if IconButton::new("+", t("zoom.in")).show(ui).clicked() {
            next = layout::zoom_step(zoom, 1);
        }
        if (next - zoom).abs() > f32::EPSILON {
            layout::set_user_zoom(ui.ctx(), next);
        }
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
        ui.add_space(space::S);
        switch::setting(
            ui,
            &mut prefs.sync_suggest,
            t("settings.sync_suggest"),
            Some(t("settings.sync_suggest_hint")),
            true,
        );
        ui.add_space(space::S);
        match state.sync_status() {
            Some(s) if s.is_active() => {
                loading::show(ui, None);
                let line = RichText::new(&s.text);
                if s.phase == SyncPhase::NeedsPhone {
                    ui.label(line.color(p.warn).strong());
                } else {
                    ui.label(line);
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    actions.push(DialogAction::CancelSync);
                }
            }
            other => {
                if let Some(s) = other {
                    ui.horizontal_wrapped(|ui| {
                        let color = if s.phase == SyncPhase::Failed {
                            p.warn
                        } else {
                            p.text_secondary
                        };
                        ui.colored_label(color, &s.text);
                        if Button::text(t("common.dismiss")).show(ui).clicked() {
                            actions.push(DialogAction::DismissSync);
                        }
                    });
                }
                if Button::primary(t("conv.sync_phone")).show(ui).clicked() {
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
                        .font(theme::semibold(text::HEADLINE))
                        .color(p.text),
                );
                ui.label(
                    RichText::new(tf("about.version", &[("v", env!("CARGO_PKG_VERSION"))]))
                        .color(p.text_secondary),
                );
                ui.label(RichText::new(t("about.desc")).color(p.text_secondary));
                ui.label(
                    RichText::new(t("about.licence"))
                        .size(crate::theme::scaled(text::CAPTION))
                        .color(p.text_secondary),
                );
            });
        });
    });
}
