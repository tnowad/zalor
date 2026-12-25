//! Every shared component in one place: the list the gallery test draws, and, in debug builds,
//! a page that shows them in the running app (Settings > About > Components), in either theme
//! and at a phone's or a window's width. Finger sizes follow what the page is used with.

use egui::{Id, Ui};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{ConfirmDialog, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::switch::Switch;
use crate::components::text_area::TextArea;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{badge::Badge, loading, menu, note, radio, section, tabs, toast::Toast};
use crate::icons;

/// The component's name, the height of its picture and what draws it.
pub(crate) type Entry = (&'static str, u16, fn(&mut Ui));

pub(crate) const ENTRIES: [Entry; 18] = [
    ("button", 210, |ui| {
        let _ = Button::primary("Save").show(ui);
        let _ = Button::secondary("Cancel").show(ui);
        let _ = Button::danger("Delete").show(ui);
        let _ = Button::text("Learn more").show(ui);
    }),
    ("icon-button", 70, |ui| {
        ui.horizontal(|ui| {
            ui.add(IconButton::new(icons::MAGNIFYING_GLASS, "Search"));
            ui.add(IconButton::new(icons::GEAR_SIX, "Settings").round());
            ui.add(IconButton::new(icons::X, "Close"));
        });
    }),
    ("list-row", 160, |ui| {
        ListRow::new(Id::unique("a"), "Nguyễn Lan")
            .subtitle("Last seen yesterday")
            .show(ui);
        ListRow::new(Id::unique("b"), "Folder")
            .subtitle("3 messages")
            .icon(icons::FOLDER)
            .show(ui);
    }),
    ("confirm-dialog", 230, |ui| {
        let dialog = ConfirmDialog::new("c", "Delete conversation", "Delete").danger();
        dialog.show(ui.ctx(), |ui| {
            ui.label("Its messages go from this device.");
        });
    }),
    ("footer", 80, |ui| {
        Footer::new("Save").show(ui);
    }),
    ("section", 150, |ui| {
        section::card(ui, "Notifications", |ui| {
            Switch::new(Id::unique("s"), true).show_row(ui, "Sound", Some("Play a sound"));
        });
    }),
    ("text-field", 130, |ui| {
        let (mut name, mut query) = (String::new(), String::from("lan"));
        TextField::new("name", &mut name)
            .hint("Group name")
            .show(ui);
        TextField::search("search", &mut query)
            .style(FieldStyle::Filled)
            .show(ui);
    }),
    ("text-area", 150, |ui| {
        let mut note = String::new();
        TextArea::new("note", "Note", &mut note)
            .hint("Write a note")
            .rows(3)
            .counter()
            .char_limit(200)
            .show(ui);
    }),
    ("tabs", 70, |ui| {
        let mut current = 0;
        tabs::show(ui, "t", &[(0, "All"), (1, "Unread")], &mut current);
    }),
    ("empty-state", 180, |ui| {
        EmptyState::new("No conversations yet")
            .detail("Add a friend to start one.")
            .icon(icons::CHAT_CIRCLE)
            .show(ui);
    }),
    ("badge-loading", 110, |ui| {
        ui.add(Badge::new(7));
        loading::show(ui, Some("Loading"));
    }),
    ("switch-checkbox", 120, |ui| {
        Switch::new(Id::unique("w"), false).show_row(ui, "Read receipts", None);
        Checkbox::new(Id::unique("x"), true, "Also delete files").show_row(ui, None);
    }),
    ("radio", 120, |ui| {
        let mut choice = 1;
        radio::show(ui, "r", &[(0, "Everyone"), (1, "Friends")], &mut choice);
    }),
    ("dropdown", 70, |ui| {
        let mut choice = 0;
        Dropdown::new("d", "Language").show(ui, &[(0, "English"), (1, "Tiếng Việt")], &mut choice);
    }),
    ("menu", 150, |ui| {
        egui::containers::menu::menu_style(ui.style_mut());
        crate::components::menu_body(ui, |ui| {
            let _ = menu::entry(ui, icons::PUSH_PIN, "Pin conversation");
            let _ = menu::entry(ui, icons::BELL_SLASH, "Mute notifications");
            ui.separator();
            let _ = menu::danger(ui, icons::X, "Delete conversation");
        });
    }),
    ("note", 90, |ui| {
        note::muted(ui, "Only you can see this.");
        note::error(ui, "Could not save. Try again.");
    }),
    ("toast", 100, |ui| {
        let mut toast = Toast::default();
        toast.say("Saved", ui.input(|i| i.time));
        toast.show(ui.ctx(), "g");
    }),
    ("states", 420, |ui| {
        let _ = Button::primary("Disabled").enabled(false).show(ui);
        let _ = Button::secondary("Disabled").enabled(false).show(ui);
        let _ = Button::danger("Disabled").enabled(false).show(ui);
        ui.horizontal(|ui| {
            ui.add(IconButton::new(icons::GEAR_SIX, "On").active(true));
            ui.add(IconButton::new(icons::X, "Off").enabled(false));
        });
        Switch::new(Id::unique("s-on"), true)
            .enabled(false)
            .show_row(ui, "Switch, disabled", None);
        Checkbox::new(Id::unique("c-off"), false, "Checkbox, disabled")
            .enabled(false)
            .show_row(ui, None);
        let mut text = String::from("Disabled field");
        TextField::new("disabled", &mut text)
            .enabled(false)
            .show(ui);
        ListRow::new(Id::unique("row-on"), "Selected row")
            .selected(true)
            .show(ui);
        Footer::new("Saving").busy(true).show(ui);
    }),
];

/// `draw` with a small margin on the window's own colour.
pub(crate) fn page(ui: &mut Ui, draw: fn(&mut Ui)) {
    let fill = crate::theme::palette(ui).surface;
    ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
    egui::Frame::new()
        .inner_margin(egui::Margin::same(crate::tokens::pad::L))
        .show(ui, draw);
}

/// What the page is set to.
#[derive(Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four switches of a developer page"
)]
struct View {
    open: bool,
    dark: bool,
    width: usize,
    toast: bool,
    ask: bool,
}

/// The widths to try; 0 takes what the window has.
const WIDTHS: [(usize, &str); 4] = [(0, "Window"), (277, "277"), (320, "320"), (360, "360")];

fn view_id() -> Id {
    Id::unique("zalor-component-gallery-view")
}

/// The button that opens the page, and the page while it is open.
pub(crate) fn launcher(ui: &mut Ui) {
    let mut view: View = ui.data(|d| d.get_temp(view_id())).unwrap_or_default();
    if Button::secondary("Components (debug)").show(ui).clicked() {
        view.open = true;
        view.dark = ui.visuals().dark_mode;
    }
    if view.open {
        let ctx = ui.ctx().clone();
        let ((), closed) = crate::modal::show(
            &ctx,
            "zalor-component-gallery",
            "Components",
            640.0,
            true,
            |ui| body(ui, &mut view),
        );
        view.open = !closed;
    }
    ui.data_mut(|d| d.insert_temp(view_id(), view));
}

fn body(ui: &mut Ui, view: &mut View) {
    crate::components::dialog::body(ui, |ui| {
        Switch::new(Id::unique("gallery-dark"), view.dark)
            .show_row(ui, "Dark theme", None)
            .clicked()
            .then(|| view.dark = !view.dark);
        radio::show(ui, "gallery-width", &WIDTHS, &mut view.width);
        ui.horizontal_wrapped(|ui| {
            view.ask |= Button::secondary("Confirm dialog").show(ui).clicked();
            view.toast |= Button::secondary("Toast").show(ui).clicked();
        });
        let theme = if view.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        let style = ui.ctx().style_of(theme);
        // The chosen theme's page behind its own components.
        egui::Frame::new()
            .fill(crate::theme::palette_of(view.dark).surface)
            .show(ui, |ui| samples(ui, style, view.width));
    });
    if view.ask {
        let dialog = ConfirmDialog::new("zalor-component-confirm", "Delete conversation", "Delete");
        let (choice, ()) = dialog.danger().show(ui.ctx(), |ui| {
            ui.label("Its messages go from this device.");
        });
        view.ask = choice.is_none();
    }
    if view.toast {
        let mut toast = Toast::default();
        toast.say("Saved", ui.input(|i| i.time));
        toast.show(ui.ctx(), "gallery");
        view.toast = false;
    }
}

fn samples(ui: &mut Ui, style: std::sync::Arc<egui::Style>, width: usize) {
    ui.set_style(style);
    if width > 0 {
        #[allow(clippy::cast_precision_loss, reason = "a few hundred points")]
        ui.set_max_width(width as f32);
    }
    for (name, _, draw) in ENTRIES {
        // These two cover the window: they are opened by the buttons above.
        if name == "confirm-dialog" || name == "toast" {
            continue;
        }
        section::title(ui, name);
        ui.push_id(name, |ui| page(ui, draw));
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_component_page_fits() {
        fits_a_finger("zalor-component-gallery", |ui| {
            ui.data_mut(|d| {
                let mut view: View = d.get_temp(view_id()).unwrap_or_default();
                view.open = true;
                d.insert_temp(view_id(), view);
            });
            launcher(ui);
        });
    }
}
