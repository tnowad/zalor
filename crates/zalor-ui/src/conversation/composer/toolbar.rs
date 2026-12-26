//! The toolbar over the input, in the official order: sticker, photo, HD, file, name card,
//! screenshot, voice, format, quick message, bank account and More. What does not fit a narrow
//! window moves into More, the least used first.

use crate::tokens::text;
use egui::{Id, Ui};
use zalor_model::group_admin::Action;
use zalor_model::{ConvId, State, StickerInfo};

use super::{
    ComposerAction, ComposerOutput, Request, icons, panel, stickers::StickerPanel, urgency,
};
use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::{loading, menu_body, touch_rows};
use crate::i18n::{t, tf};
use crate::input_mode;
use crate::tokens::{size, space};

/// The toolbar's height with a mouse (its divider below it is one more pixel row).
const HEIGHT: f32 = 40.0;
/// From one button to the next, at most, with a mouse (the official client's pitch).
const PITCH: f32 = 44.0;
/// Between two buttons before one of them moves into More.
const MIN_GAP: f32 = 4.0;
/// Between the outer buttons and the window's edges.
const EDGE: f32 = crate::tokens::space::M;
/// The official toolbar draws thin 20 px icons.
const GLYPH: f32 = 23.0;
const QUICK_WIDTH: f32 = 280.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Sticker,
    Photos,
    Hd,
    File,
    NameCard,
    Screenshot,
    Voice,
    Format,
    Quick,
    Bank,
}

/// As they sit on the bar.
const ORDER: [Tool; 10] = [
    Tool::Sticker,
    Tool::Photos,
    Tool::Hd,
    Tool::File,
    Tool::NameCard,
    Tool::Screenshot,
    Tool::Voice,
    Tool::Format,
    Tool::Quick,
    Tool::Bank,
];

/// The first stay longest.
const PRIORITY: [Tool; 10] = [
    Tool::Voice,
    Tool::Sticker,
    Tool::Photos,
    Tool::File,
    Tool::Format,
    Tool::Quick,
    Tool::Screenshot,
    Tool::NameCard,
    Tool::Hd,
    Tool::Bank,
];

/// The tools with their own button on a bar `width` wide of `side`-wide buttons, in bar order.
/// Voice and sticker always have one; the More button is not in the list. Without a screen to
/// `capture` there is no screenshot.
pub(super) fn visible(width: f32, side: f32, capture: bool) -> Vec<Tool> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a handful of buttons"
    )]
    let slots = ((width - 2.0 * EDGE + MIN_GAP) / (side + MIN_GAP)).max(0.0) as usize;
    let priority: Vec<Tool> = offered(&PRIORITY, capture).collect();
    let keep = &priority[..slots.saturating_sub(1).clamp(2, priority.len())];
    offered(&ORDER, capture)
        .filter(|t| keep.contains(t))
        .collect()
}

/// `tools` less what this build cannot do.
fn offered(tools: &[Tool], capture: bool) -> impl Iterator<Item = Tool> {
    tools
        .iter()
        .copied()
        .filter(move |t| capture || *t != Tool::Screenshot)
}

/// What the toolbar changes and reports.
pub(super) struct Toolbar<'a> {
    pub format_open: &'a mut bool,
    pub stickers: &'a mut StickerPanel,
    pub picker: &'a mut crate::emoji_picker::Picker,
    pub emoji: &'a mut Option<String>,
    pub actions: &'a mut Vec<ComposerAction>,
    pub sticker: &'a mut Option<StickerInfo>,
    pub out: &'a mut Vec<ComposerOutput>,
    pub quick_pick: &'a mut Option<String>,
    pub manage_quick: &'a mut bool,
    pub record: &'a mut bool,
    pub writing: &'a mut Option<super::writing::Tool>,
}

impl Toolbar<'_> {
    /// The toolbar row and the divider under it.
    pub(super) fn show(mut self, ui: &mut Ui, state: &State, conv: &ConvId, group: bool) {
        let p = crate::theme::palette(ui);
        let width = ui.available_width();
        let height = input_mode::target(ui.ctx(), HEIGHT);
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(width, height));
                let capture = crate::attach::capture_shown(ui.ctx());
                // The microphone is asked for and read by the main window.
                let surface = crate::host::on_surface(ui.ctx());
                let here = |t: &Tool| *t != Tool::Voice || !surface;
                let mut tools = visible(width, side, capture);
                tools.retain(|t| here(t));
                #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
                let count = (tools.len() + 1) as f32;
                let gap = ((width - 2.0 * EDGE - count * side) / (count - 1.0))
                    .clamp(0.0, (PITCH - side).max(MIN_GAP));
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space((EDGE - gap / 2.0).max(0.0));
                let mut quick = None;
                for &tool in &tools {
                    let button = self.button(ui, state, tool);
                    if tool == Tool::Quick {
                        quick = Some(button);
                    }
                }
                let more = IconButton::new(crate::icons::DOTS_THREE, t("common.more"))
                    .thin(GLYPH)
                    .show(ui);
                self.quick_popup(state, quick.as_ref(), &more);
                let hidden: Vec<Tool> = offered(&ORDER, capture)
                    .filter(|t| !tools.contains(t) && here(t))
                    .collect();
                self.more_menu(&more, state, conv, group, &hidden);
            },
        );
        let rule = ui.available_rect_before_wrap();
        ui.painter().hline(
            rule.x_range(),
            rule.min.y + 0.5,
            egui::Stroke::new(1.0, p.divider),
        );
        ui.add_space(space::XXS);
    }

    /// One tool's button on the bar.
    fn button(&mut self, ui: &mut Ui, state: &State, tool: Tool) -> egui::Response {
        let thin = |ui: &mut Ui, icon: &str, hint: &str, active: bool| {
            IconButton::new(icon, hint)
                .thin(GLYPH)
                .active(active)
                .show(ui)
        };
        if tool == Tool::Hd {
            let on = crate::attach::hd_shown(ui.ctx());
            let paint = |p: &egui::Painter, c, color| {
                p.text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    "HD",
                    crate::theme::semibold(text::SMALL),
                    color,
                );
            };
            let button = IconButton::painted(label(ui, tool), &paint)
                .active(on)
                .show(ui);
            if button.clicked() {
                self.run(ui.ctx(), tool);
            }
            return button;
        }
        let active = tool == Tool::Format && *self.format_open;
        let button = thin(ui, icon(tool), label(ui, tool), active);
        // Quick messages open a popup of their own ([`Self::quick_popup`]).
        if button.clicked() {
            self.run(ui.ctx(), tool);
        }
        match tool {
            Tool::Sticker => self.sticker_popup(ui, state, &button),
            Tool::Screenshot => {
                button.context_menu(|ui| {
                    menu_body(ui, |ui| self.screenshot_variants(ui));
                });
            }
            _ => {}
        }
        button
    }

    /// What a click on `tool` does, from the bar or from More.
    fn run(&mut self, ctx: &egui::Context, tool: Tool) {
        match tool {
            Tool::Sticker => self.picker.tab = crate::emoji_picker::Tab::Sticker,
            Tool::Photos => self.actions.push(ComposerAction::PickPhotos),
            Tool::Hd => self.actions.push(ComposerAction::ToggleHdPhotos),
            Tool::File => self.actions.push(ComposerAction::AttachFile),
            Tool::NameCard => self.actions.push(ComposerAction::ShareContact),
            Tool::Screenshot => self
                .actions
                .push(ComposerAction::Screenshot { hide_window: false }),
            Tool::Voice => *self.record = true,
            Tool::Format => *self.format_open = !*self.format_open,
            Tool::Quick => {
                self.out
                    .push(ComposerOutput::Request(Request::QuickMessages));
                ctx.request_repaint();
            }
            Tool::Bank => self.actions.push(ComposerAction::BankAccount),
        }
    }

    fn sticker_popup(&mut self, ui: &mut Ui, state: &State, button: &egui::Response) {
        // A birthday card's "Send a greeting" asks for the sticker panel.
        if crate::template_card::take_greet(ui.ctx()) {
            self.picker.tab = crate::emoji_picker::Tab::Sticker;
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(button));
        }
        egui::Popup::menu(button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| {
                let chosen = panel::show(ui, self.picker, self.stickers, state);
                self.out
                    .extend(chosen.requests.into_iter().map(ComposerOutput::Request));
                if chosen.sticker.is_some() {
                    *self.sticker = chosen.sticker;
                    ui.close();
                }
                if let Some(g) = chosen.gif {
                    self.out.push(ComposerOutput::Gif(g));
                    ui.close();
                }
                if chosen.emoji.is_some() {
                    *self.emoji = chosen.emoji;
                }
            });
    }

    fn screenshot_variants(&mut self, ui: &mut Ui) {
        if crate::components::menu::entry(
            ui,
            crate::icons::SELECTION,
            t("composer.screenshot_hidden"),
        )
        .clicked()
        {
            self.actions
                .push(ComposerAction::Screenshot { hide_window: true });
            ui.close();
        }
        for secs in [3u8, 5] {
            let label = tf("composer.screenshot_delay", &[("s", &secs.to_string())]);
            if crate::components::menu::entry(ui, crate::icons::SELECTION, &label).clicked() {
                self.actions
                    .push(ComposerAction::ScreenshotDelayed { secs });
                ui.close();
            }
        }
    }

    /// The list of quick messages, over its button or, without one, over More.
    fn quick_popup(
        &mut self,
        state: &State,
        button: Option<&egui::Response>,
        more: &egui::Response,
    ) {
        let popup = match button {
            Some(button) => egui::Popup::menu(button),
            None => egui::Popup::from_response(more)
                .kind(egui::PopupKind::Menu)
                .layout(egui::Layout::top_down_justified(egui::Align::Min))
                .open_memory(None),
        };
        popup
            .id(quick_popup_id())
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| {
                touch_rows(ui);
                let screen = ui.ctx().content_rect();
                ui.set_width(QUICK_WIDTH.min(screen.width() - 2.0 * space::XL));
                let p = crate::theme::palette(ui);
                ui.label(egui::RichText::new(t("composer.quick_messages")).strong());
                ui.label(
                    egui::RichText::new(t("composer.quick_hint"))
                        .small()
                        .color(p.text_secondary),
                );
                if Button::secondary(t("composer.quick_manage"))
                    .full_width()
                    .show(ui)
                    .clicked()
                {
                    *self.manage_quick = true;
                    ui.close();
                }
                ui.separator();
                match state.composer().quick_messages() {
                    None => loading::show(ui, None),
                    Some([]) => {
                        crate::components::note::muted(ui, t("composer.no_quick"));
                    }
                    Some(list) => {
                        let scrolled = egui::ScrollArea::vertical()
                            .max_height((screen.height() - 240.0).clamp(80.0, 260.0))
                            .show(ui, |ui| {
                                for m in list {
                                    let first = m.text.lines().next().unwrap_or_default();
                                    if ui
                                        .add(
                                            egui::Button::new(format!("/{}  {first}", m.keyword))
                                                .frame_when_inactive(false)
                                                .truncate(),
                                        )
                                        .on_hover_text(&m.text)
                                        .clicked()
                                    {
                                        *self.quick_pick = Some(m.text.clone());
                                        ui.close();
                                    }
                                }
                            });
                        crate::components::scroll::finger_scroll(ui, &scrolled);
                    }
                }
            });
    }

    fn more_menu(
        &mut self,
        more: &egui::Response,
        state: &State,
        conv: &ConvId,
        group: bool,
        hidden: &[Tool],
    ) {
        egui::Popup::menu(more)
            .id(Id::unique("zalor-composer-more"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| {
                menu_body(ui, |ui| self.more_entries(ui, state, conv, group, hidden));
            });
    }

    fn more_entries(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        group: bool,
        hidden: &[Tool],
    ) {
        for &tool in hidden {
            // "HD" is a word that is its own picture.
            let (glyph, words) = if tool == Tool::Hd {
                ("", label(ui, tool))
            } else {
                (icon(tool), label(ui, tool))
            };
            let on = match tool {
                Tool::Format => *self.format_open,
                Tool::Hd => crate::attach::hd_shown(ui.ctx()),
                _ => false,
            };
            if crate::components::menu::toggle(ui, on, glyph, words).clicked() {
                self.run(ui.ctx(), tool);
                if tool == Tool::Quick {
                    egui::Popup::open_id(ui.ctx(), quick_popup_id());
                }
            }
            if tool == Tool::Screenshot {
                self.screenshot_variants(ui);
            }
        }
        if !hidden.is_empty() {
            ui.separator();
        }
        // What the group's settings reserve to admins is greyed out, with the reason.
        let entry = |ui: &mut Ui, icon: &str, label: &str, allowed: bool| {
            crate::components::menu::entry_if(ui, allowed, icon, label, t("gadmin.err_permission"))
                .clicked()
        };
        let may_poll = state.may(conv, Action::CreatePoll);
        let may_post = state.may(conv, Action::CreateNote);
        if group && entry(ui, icons::CHART_BAR, t("tools.create_poll"), may_poll) {
            self.actions.push(ComposerAction::CreatePoll);
        }
        if entry(ui, icons::ALARM, t("tools.create_reminder"), may_post) {
            self.actions.push(ComposerAction::CreateReminder);
        }
        if group && entry(ui, icons::NOTE_PENCIL, t("tools.create_note"), may_post) {
            self.actions.push(ComposerAction::CreateNote);
        }
        for (icon, label, action) in [
            (
                crate::icons::FOLDER,
                t("attach.send_folder"),
                ComposerAction::SendFolder,
            ),
            (
                crate::icons::FILE,
                t("docs.picker_title"),
                ComposerAction::MyDocuments,
            ),
            (
                crate::icons::IMAGE,
                t("editor.edit_and_send"),
                ComposerAction::EditPhotos,
            ),
            (
                icons::NOTE_PENCIL,
                t("editor.doodle"),
                ComposerAction::Doodle,
            ),
            (
                crate::icons::FILE,
                t("scan.title"),
                ComposerAction::ScanDocument,
            ),
        ] {
            // Android has no folder to pick.
            if cfg!(target_os = "android") && action == ComposerAction::SendFolder {
                continue;
            }
            if crate::components::menu::entry(ui, icon, label).clicked() {
                self.actions.push(action);
            }
        }
        self.writing_entries(ui);
        urgency::menu(ui, state, conv, self.out);
    }

    /// The writing tools ([`super::writing`]).
    fn writing_entries(&mut self, ui: &mut Ui) {
        for (icon, label, tool) in [
            (
                icons::NOTE_PENCIL,
                "writing.editor_title",
                super::writing::Tool::Editor,
            ),
            (
                icons::ALARM,
                "writing.send_later",
                super::writing::Tool::Later,
            ),
            (
                icons::ALARM,
                "writing.planned_title",
                super::writing::Tool::Planned,
            ),
            (
                crate::icons::LIGHTNING,
                "writing.library_title",
                super::writing::Tool::Library,
            ),
            (
                crate::icons::TEXT_AA,
                "writing.spelling_title",
                super::writing::Tool::Spelling,
            ),
        ] {
            if ui.button(format!("{icon}  {}", t(label))).clicked() {
                *self.writing = Some(tool);
            }
        }
    }
}

fn quick_popup_id() -> Id {
    Id::unique("zalor-composer-quick")
}

fn icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Sticker => crate::icons::STICKER,
        Tool::Photos => crate::icons::IMAGE,
        Tool::Hd => "",
        Tool::File => crate::icons::PAPERCLIP,
        Tool::NameCard => crate::icons::IDENTIFICATION_CARD,
        Tool::Screenshot => crate::icons::SELECTION,
        Tool::Voice => crate::icons::MICROPHONE,
        Tool::Format => crate::icons::TEXT_AA,
        Tool::Quick => crate::icons::LIGHTNING,
        Tool::Bank => icons::BANK,
    }
}

fn label(ui: &Ui, tool: Tool) -> &'static str {
    match tool {
        Tool::Sticker => t("composer.stickers"),
        Tool::Photos => t("attach.send_photos"),
        Tool::Hd if crate::attach::hd_shown(ui.ctx()) => t("composer.hd_on"),
        Tool::Hd => t("composer.hd_off"),
        Tool::File => t("composer.attach_file"),
        Tool::NameCard => t("composer.name_card"),
        Tool::Screenshot => t("composer.screenshot"),
        Tool::Voice => t("voice_rec.tip"),
        Tool::Format => t("composer.format_text"),
        Tool::Quick => t("composer.quick_messages"),
        Tool::Bank => t("attach.send_bank"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_bar_keeps_the_most_used_tools() {
        assert_eq!(visible(1000.0, 32.0, true), ORDER);
        for (width, side) in [(360.0, 32.0), (360.0, 44.0), (320.0, 44.0), (100.0, 44.0)] {
            let shown = visible(width, side, true);
            assert!(shown.contains(&Tool::Voice) && shown.contains(&Tool::Sticker));
            // With More, everything fits.
            #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
            let taken = (shown.len() + 1) as f32 * side;
            assert!(
                width < 200.0 || taken <= width - 2.0 * EDGE,
                "{width} {side}"
            );
            assert!(shown.len() < ORDER.len());
        }
        assert_eq!(
            visible(360.0, 44.0, true),
            [
                Tool::Sticker,
                Tool::Photos,
                Tool::File,
                Tool::Voice,
                Tool::Format,
                Tool::Quick
            ]
        );
    }

    #[test]
    fn a_build_that_cannot_capture_offers_no_screenshot() {
        for width in [360.0, 800.0, 1000.0] {
            let shown = visible(width, 44.0, false);
            assert!(!shown.contains(&Tool::Screenshot), "{width}");
        }
        // More takes what is left out of `offered`, not of `ORDER`.
        assert!(offered(&ORDER, false).all(|t| t != Tool::Screenshot));
        assert_eq!(offered(&ORDER, false).count(), ORDER.len() - 1);
    }
}
