//! Every control a screen reader can act on has a name: the chat screen, each settings page,
//! the palette and the dialogs of the window's own.

use egui::accesskit::{Node, Role, TreeUpdate};
use zalor_model::{ClientEvent, ListEvent};

use super::perf_tests::{Bench, model_with};
use crate::dialogs::{Dialog, Page};

/// The roles a person presses or types into.
fn acts(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::CheckBox
            | Role::RadioButton
            | Role::Switch
            | Role::ComboBox
            | Role::Slider
            | Role::Link
            | Role::Tab
            | Role::MenuItem
            | Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::PasswordInput
    )
}

fn named(node: &Node, update: &TreeUpdate) -> bool {
    let has = |n: &Node| {
        [n.label(), n.value()]
            .into_iter()
            .flatten()
            .any(|s| !s.trim().is_empty())
    };
    let text_input = matches!(
        node.role(),
        Role::TextInput | Role::MultilineTextInput | Role::SearchInput | Role::PasswordInput
    );
    // What is typed in a field is not its name.
    let own = if text_input {
        node.label().is_some_and(|s| !s.trim().is_empty()) || node.placeholder().is_some()
    } else {
        has(node)
    };
    own || node
        .labelled_by()
        .iter()
        .any(|id| update.nodes.iter().any(|(n, node)| n == id && has(node)))
}

/// The nameless controls on screen, described well enough to find them.
fn nameless(bench: &mut Bench, what: &str) -> Vec<String> {
    for _ in 0..3 {
        bench.frame(Vec::new());
    }
    let (output, _) = bench.run(Vec::new());
    let update = output
        .platform_output
        .accesskit_update
        .expect("accesskit is on");
    update
        .nodes
        .iter()
        .filter(|(_, n)| acts(n.role()) && !n.is_hidden() && !named(n, &update))
        .map(|(_, n)| format!("{what}: {:?} at {:?}", n.role(), n.bounds()))
        .collect()
}

#[test]
fn every_control_has_an_accessible_name() {
    let mut found = Vec::new();
    for (size, label) in [
        (egui::vec2(1280.0, 800.0), "wide"),
        (egui::vec2(360.0, 800.0), "narrow"),
    ] {
        let (model, _commands) = model_with(30);
        model
            .lock()
            .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let mut bench = Bench::new(model, size);
        bench.ctx.enable_accesskit();
        found.extend(nameless(&mut bench, &format!("{label} chat")));
        for page in [
            Page::General,
            Page::Notifications,
            Page::Privacy,
            Page::Shortcuts,
            Page::Calls,
            Page::Storage,
            Page::Sync,
            Page::About,
        ] {
            bench.app.set_dialog(Some(Dialog::Settings(page)));
            found.extend(nameless(&mut bench, &format!("{label} {page:?}")));
        }
        for dialog in [Dialog::Shortcuts, Dialog::Account] {
            bench.app.set_dialog(Some(dialog));
            found.extend(nameless(&mut bench, &format!("{label} {dialog:?}")));
        }
        bench.app.set_dialog(None);
        bench.app.toggle_palette();
        found.extend(nameless(&mut bench, &format!("{label} palette")));
    }
    assert!(
        found.is_empty(),
        "{} unnamed:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// The check above can fail: a button with nothing to read is found.
#[test]
fn a_button_without_a_name_is_found() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = ui.button("");
    });
    out.textures_delta.clear();
    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit is on");
    assert!(
        update
            .nodes
            .iter()
            .any(|(_, n)| acts(n.role()) && !named(n, &update))
    );
}
