//! Every dialog of the app, and the check that draws it. [`DRAWN`] pairs what
//! `fits_a_finger` is called with and the dialog it must draw; the check fails when it does not,
//! and [`every_dialog_in_the_code_is_checked`] fails on a dialog the code opens that is not
//! here. So a new dialog cannot be left out.

use std::collections::BTreeSet;
use std::path::Path;

/// (what [`crate::responsive_tests::fits_a_finger`] is called with, the modal's id).
pub(crate) const DRAWN: &[(&str, &str)] = &[
    ("add account", "zalor-add-account"),
    ("remove account", "zalor-remove-account"),
    ("call sound and notes", "zalor-call-tools"),
    ("call question", "zalor-call-ask"),
    ("call shortcut", "zalor-call-shortcut"),
    ("card-action", "card-action"),
    ("catalogs", "catalogs"),
    ("chat-delete", "chat-delete"),
    ("chat-labels", "chat-labels"),
    ("chat-pin-limit", "chat-pin-limit"),
    ("group-admin-analyzer", "group-admin-analyzer"),
    ("group-admin-confirm", "group-admin-confirm"),
    ("group-admin-join", "group-admin-join"),
    ("group-admin-link", "group-admin-link"),
    ("group-admin-members", "group-admin-members"),
    ("group-admin-settings", "group-admin-settings"),
    ("group-admin-storage", "group-admin-storage"),
    ("hidden chat PIN", "hidden-pin-gate"),
    ("my-docs-delete", "my-docs-delete"),
    ("my documents", "my-docs-picker"),
    ("qr-camera", "qr-camera"),
    ("qr-scan", "qr-scan"),
    ("row.add_to_group", "row-add-to-group"),
    ("new hidden-chat PIN", "row-hidden-pin"),
    ("row.nickname", "row-nickname"),
    ("row.unfriend", "row-unfriend"),
    ("vanish-intro", "vanish-intro"),
    ("account", "zalor-account"),
    ("add members", "zalor-add-members"),
    ("add to groups", "zalor-add-to-groups"),
    ("new reminder", "zalor-agenda"),
    ("set a passcode", "zalor-app-lock"),
    ("auto reply editor", "zalor-auto-reply"),
    ("avatar", "zalor-avatar"),
    ("old pictures", "zalor-avatar-history"),
    ("zalor-away-summary", "zalor-away-summary"),
    ("zalor-backdrop", "zalor-backdrop"),
    ("bank account", "zalor-bank-card"),
    ("zalor-board", "zalor-board"),
    ("busy summary", "zalor-busy-summary"),
    ("add to the call", "zalor-call-add"),
    ("zalor-call-history", "zalor-call-history"),
    ("zalor-call-problem", "zalor-call-problem"),
    ("zalor-call-tools", "zalor-call-tools"),
    ("zalor-catalog-delete", "zalor-catalog-delete"),
    ("zalor-catalog-move", "zalor-catalog-move"),
    ("zalor-catalog-name", "zalor-catalog-name"),
    ("zalor-catalog-product", "zalor-catalog-product"),
    ("zalor-collection-delete", "zalor-collection-delete"),
    ("zalor-collections", "zalor-collections"),
    ("zalor-crash-offer", "zalor-crash-offer"),
    ("zalor-create-poll", "zalor-create-poll"),
    ("zalor-date-jump", "zalor-date-jump"),
    ("zalor-e2ee-group-full", "zalor-e2ee-group-full"),
    ("encryption introduction", "zalor-e2ee-intro"),
    ("zalor-e2ee-leave", "zalor-e2ee-leave"),
    ("zalor-e2ee-offer", "zalor-e2ee-offer"),
    ("encrypted chats setup", "zalor-e2ee-setup"),
    ("profile editor", "zalor-edit-profile"),
    ("zalor-export", "zalor-export"),
    ("zalor-folder-delete", "zalor-folder-delete"),
    ("zalor-folder-edit", "zalor-folder-edit"),
    ("zalor-folders", "zalor-folders"),
    ("forward", "zalor-forward"),
    ("gallery copies", "zalor-gallery-copies"),
    ("gallery delete", "zalor-gallery-delete"),
    ("gallery forward", "zalor-gallery-forward"),
    ("gallery lookalikes", "zalor-gallery-lookalikes"),
    ("gallery memories", "zalor-gallery-memories"),
    ("zalor-incoming-call", "zalor-incoming-call"),
    ("zalor-invite-report", "zalor-invite-report"),
    ("zalor-link-ask", "zalor-link-ask"),
    ("maintenance", "zalor-maintenance"),
    ("zalor-msg-detail", "zalor-msg-detail"),
    ("delete selected", "zalor-multi-confirm"),
    ("new group", "zalor-new-group"),
    ("zalor-note", "zalor-note"),
    ("copy text dialog", "zalor-ocr-text"),
    ("zalor-open-file", "zalor-open-file"),
    ("outbox sheet", "zalor-outbox"),
    ("send again", "zalor-outbox-again"),
    ("ownerless question", "zalor-ownerless"),
    ("ownerless claim", "zalor-ownerless-claim"),
    ("ownerless delete", "zalor-ownerless-delete"),
    ("zalor-palette", "zalor-palette"),
    ("photo editor", "zalor-photo-editor"),
    ("zalor-pin-preview", "zalor-pin-preview"),
    ("zalor-place", "zalor-place"),
    ("zalor-poll", "zalor-poll"),
    ("zalor-privacy-delete", "zalor-privacy-delete"),
    ("zalor-privacy-start-over", "zalor-privacy-start-over"),
    ("a stranger's profile", "zalor-profile"),
    ("zalor-quick-delete", "zalor-quick-delete"),
    ("quick message form", "zalor-quick-form"),
    ("quick message form", "zalor-quick-manager"),
    ("zalor-reminder", "zalor-reminder"),
    ("zalor-reminder-delete", "zalor-reminder-delete"),
    ("zalor-reminder-info", "zalor-reminder-info"),
    ("screenshot", "zalor-screenshot"),
    ("seen by", "zalor-seen-by"),
    ("zalor-select-confirm", "zalor-select-confirm"),
    ("zalor-select-failed", "zalor-select-failed"),
    ("send to", "zalor-send-to"),
    ("zalor-send-with-details", "zalor-send-with-details"),
    ("expired session", "zalor-session-expired"),
    ("About", "zalor-settings"),
    ("share contact", "zalor-share-contact"),
    ("share link", "zalor-share-group-link"),
    ("zalor-share-picker", "zalor-share-picker"),
    ("zalor-sheet-paste", "zalor-sheet-paste"),
    ("zalor-shortcuts", "zalor-shortcuts"),
    (
        "zalor-signed-out-diagnostics",
        "zalor-signed-out-diagnostics",
    ),
    ("zalor-snooze", "zalor-snooze"),
    ("sticker maker, no picture", "zalor-sticker-maker"),
    ("zalor-sticker-pack", "zalor-sticker-pack"),
    ("own sticker packs", "zalor-sticker-store"),
    ("zalor-storage-confirm", "zalor-storage-confirm"),
    (
        "zalor-storage-history-confirm",
        "zalor-storage-history-confirm",
    ),
    ("zalor-todo-delete", "zalor-todo-delete"),
    ("new task", "zalor-todo-editor"),
    ("zalor-translate-consent", "zalor-translate-consent"),
    ("zalor-translation", "zalor-translation"),
    ("zalor-video-editor", "zalor-video-editor"),
    ("discard recording", "zalor-voice-discard"),
    ("zalor-who-reacted", "zalor-who-reacted"),
    ("ask before @All", "zalor-ask-all"),
    ("writing editor", "zalor-editor"),
    ("own quick messages", "zalor-library"),
    ("planned messages", "zalor-planned"),
    ("send later", "zalor-send-later"),
    ("spelling", "zalor-spelling"),
];

/// Places that open a modal whose id is not written there, by file: each is checked through the
/// entry of [`DRAWN`] named in the comment.
const BY_VARIABLE: &[(&str, usize)] = &[
    // "set a passcode": the passcode's own questions.
    ("account/app_lock_ui.rs", 1),
    // "report a message" and "row.report" give the report its id.
    ("chats/row_dialogs.rs", 1),
    // The details as a drawer: `screen_size_tests`.
    ("conversation/info_panel.rs", 1),
    // "disappearing messages".
    ("conversation/vanish_ui.rs", 1),
];

/// After the frames of a check of `what`: the dialogs it stands for were among what was drawn.
pub(crate) fn assert_drawn(what: &str, ctx: &egui::Context) {
    let drawn = crate::modal::drawn(ctx);
    for (_, id) in DRAWN.iter().filter(|(name, _)| *name == what) {
        assert!(
            drawn.contains(&egui::Id::unique(id)),
            "{what}: the dialog {id:?} was not drawn, so nothing of it was checked"
        );
    }
}

/// The sources under `folder`, tests among them or not, by their path below `root`.
pub(crate) fn sources(root: &Path, folder: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).expect("the source folder") {
        let path = entry.expect("a source file").path();
        if path.is_dir() {
            sources(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path.strip_prefix(root).expect("below the root");
            let name = name.to_string_lossy().replace('\\', "/");
            let code = std::fs::read_to_string(&path).expect("readable");
            // A checkout on Windows may end its lines with "\r\n".
            out.push((name, code.replace("\r\n", "\n")));
        }
    }
}

/// The calls in `code` that open a modal: the id each writes, or `None` for a variable one.
fn opened(code: &str) -> Vec<Option<String>> {
    // How many arguments stand before the id.
    const CALLS: [(&str, usize); 7] = [
        ("modal::show(", 1),
        ("modal::show_with(", 1),
        ("modal::show_pinned(", 1),
        ("modal::show_form(", 1),
        ("modal::show_form_with(", 1),
        ("ConfirmDialog::new(", 0),
        ("egui::Modal::new(", 0),
    ];
    let mut found = Vec::new();
    for (call, before) in CALLS {
        for (at, _) in code.match_indices(call) {
            let argument = code[at + call.len()..].split(',').nth(before);
            let argument = argument.unwrap_or_default().trim();
            found.push(
                argument
                    .strip_prefix('"')
                    .and_then(|a| a.strip_suffix('"'))
                    .map(str::to_owned),
            );
        }
    }
    found
}

#[test]
fn every_dialog_in_the_code_is_checked() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = Vec::new();
    sources(&root, &root, &mut all);
    let listed: BTreeSet<&str> = DRAWN.iter().map(|(_, id)| *id).collect();
    let mut in_code = BTreeSet::new();
    let mut by_variable = Vec::new();
    for (file, code) in &all {
        let own = file.starts_with("components/") || file == "style/modal.rs";
        if own || file.contains("tests") {
            continue;
        }
        let code = code.split("#[cfg(test)]\nmod ").next().unwrap_or(code);
        let found = opened(code);
        let variable = found.iter().filter(|id| id.is_none()).count();
        if variable > 0 {
            by_variable.push((file.as_str(), variable));
        }
        in_code.extend(found.into_iter().flatten());
    }
    by_variable.sort_unstable();
    assert_eq!(
        by_variable, BY_VARIABLE,
        "modals opened with an id from a variable differ from the list"
    );
    let missing: Vec<&String> = in_code
        .iter()
        .filter(|id| !listed.contains(id.as_str()))
        .collect();
    let gone: Vec<&&str> = listed.iter().filter(|id| !in_code.contains(**id)).collect();
    assert!(
        missing.is_empty() && gone.is_empty(),
        "DRAWN in ui_tests/screen_list.rs and the code differ.\nNot checked (draw each with \
         fits_a_finger and list it): {missing:#?}\nListed but not in the code: {gone:#?}"
    );
    // Each name is one a test really checks.
    let unchecked: Vec<&str> = DRAWN
        .iter()
        .map(|(what, _)| *what)
        .filter(|what| {
            let quoted = format!("\"{what}\"");
            !all.iter().any(|(file, code)| {
                if file == "ui_tests/screen_list.rs" {
                    false
                } else if file.contains("tests") {
                    code.contains(&quoted)
                } else {
                    // Only the file's own tests, not the call that opens the dialog.
                    code.split("#[cfg(test)]")
                        .skip(1)
                        .any(|tests| tests.contains(&quoted))
                }
            })
        })
        .collect();
    assert_eq!(unchecked, Vec::<&str>::new(), "no test is called so");
}
