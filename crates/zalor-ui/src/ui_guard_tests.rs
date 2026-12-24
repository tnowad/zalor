//! Keeps screens on the shared components (`docs/ui-components.md`): a file outside
//! `components/` that uses one of egui's controls with a shared replacement fails here, unless
//! it is listed below with the reason.

use std::path::Path;

/// What a screen should not call: the component for each is in `docs/ui-components.md`.
const STOCK: [&str; 16] = [
    "egui::Button::",
    "ui.button(",
    "small_button(",
    "egui::Checkbox",
    ".checkbox(",
    "egui::RadioButton",
    ".radio(",
    ".radio_value(",
    "ComboBox::",
    "selectable_label(",
    "selectable_value(",
    "SelectableLabel",
    "TextEdit::singleline",
    "TextEdit::multiline",
    "text_edit_singleline(",
    "text_edit_multiline(",
];

/// The same controls brought in by name, which would hide them from [`STOCK`].
const IMPORTS: [&str; 5] = ["Button", "Checkbox", "RadioButton", "ComboBox", "TextEdit"];

/// Uses that stay on egui's own control on purpose.
const DELIBERATE: &[&str] = &[
    // The bank list is long and has a search of its own, which `Dropdown` does not.
    "attach/dialogs.rs",
    // Context and popup menu items, sized by `menu_body` or `touch_rows`.
    "attach/editor.rs",
    "message_log/menu.rs",
    "msg_menu.rs",
    "pin_banner.rs",
    "tools_menu.rs",
    "chat_list.rs",
    "chat_list_menu.rs",
    "chat_select.rs",
    "group_admin/members.rs",
    "group_admin/storage.rs",
    "noti_center.rs",
    "speech_ui.rs",
    "starred_list.rs",
    "video_view.rs",
    // The row menu's entries, some in the error colour.
    "contacts/mod.rs",
    // Removable chips of the picked people, and a card's quick replies.
    "new_group.rs",
    "card_actions.rs",
    // The emoji of a reaction picker and the tabs of who reacted.
    "reactions.rs",
    // A calendar's day cells.
    "group_tools/board.rs",
    // The coloured call pills, drawn over the accent strip and the video.
    "call_bar.rs",
];

/// Files that other branches were changing when this check was added. Remove an entry once its
/// file passes; do not add to this list.
const PENDING: &[&str] = &["composer/", "conversation.rs"];

/// A list entry is a file, or a folder with its `/`.
fn listed(list: &[&str], file: &str) -> bool {
    list.iter()
        .any(|entry| file == *entry || (entry.ends_with('/') && file.starts_with(entry)))
}

/// The lines of `source` before its test module that use a stock control.
fn stock_uses(source: &str) -> Vec<(usize, &str)> {
    let code = source
        .find("#[cfg(test)]\nmod ")
        .map_or(source, |end| &source[..end]);
    let mut uses = Vec::new();
    let mut importing = false;
    for (number, line) in code.lines().enumerate() {
        let line = line.trim();
        if line.starts_with("//") {
            continue;
        }
        importing |= line.starts_with("use egui::");
        let imported = importing
            && line
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| IMPORTS.contains(&word));
        if imported || STOCK.iter().any(|stock| line.contains(stock)) {
            uses.push((number + 1, line));
        }
        importing &= !line.ends_with(';');
    }
    uses
}

fn check(root: &Path, dir: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("the source folder") {
        let path = entry.expect("a source file").path();
        let file = path
            .strip_prefix(root)
            .expect("inside the source folder")
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            if file != "components" && !file.ends_with("tests") {
                check(root, &path, found);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs")
            && !path
                .file_stem()
                .is_some_and(|stem| stem.to_string_lossy().ends_with("tests"))
            && !listed(DELIBERATE, &file)
            && !listed(PENDING, &file)
        {
            let source = std::fs::read_to_string(&path).expect("a readable source file");
            for (line, text) in stock_uses(&source) {
                found.push(format!("src/{file}:{line}: {text}"));
            }
        }
    }
}

#[test]
fn screens_use_the_shared_components() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    check(&root, &root, &mut found);
    found.sort();
    assert!(
        found.is_empty(),
        "egui's own controls where a shared component exists (see docs/ui-components.md):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_calls_and_imports() {
    let source = "use egui::{\n    Button, Ui,\n};\n// ui.button(\nfn f() { ui.button(\"a\"); }\n\
                  Button::primary(\"a\");\n#[cfg(test)]\nmod tests { ui.checkbox() }\n";
    let lines: Vec<usize> = stock_uses(source).iter().map(|u| u.0).collect();
    assert_eq!(lines, [2, 5]);
}
