//! Keeps screens on the shared components (`docs/ui-components.md`): a file outside
//! `components/` that uses one of egui's controls with a shared replacement fails here, unless
//! it is listed below with the reason. [`values`] does the same for sizes and colours.

mod keys;
mod locale;
mod values;

use std::fmt::Write as _;
use std::path::Path;

/// What a screen should not call: the component for each is in `docs/ui-components.md`.
const STOCK: [&str; 20] = [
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
    // Grey and red lines are `components::note`, so that every screen words them alike.
    "ui.weak(",
    "colored_label(p.error",
    "colored_label(theme::palette(ui).error",
    "colored_label(ui.visuals().error_fg_color",
];

/// The same controls brought in by name, which would hide them from [`STOCK`].
const IMPORTS: [&str; 5] = ["Button", "Checkbox", "RadioButton", "ComboBox", "TextEdit"];

/// Uses that stay on egui's own control on purpose: the file and how many lines of it. A count
/// that differs fails, so a new use in one of these files is caught too.
const DELIBERATE: &[(&str, usize)] = &[
    // The bank list is long and has a search of its own, which `Dropdown` does not.
    ("attach/dialogs.rs", 1),
    ("chats/chat_list/rows.rs", 1),
    ("gallery/grid.rs", 6),
    ("chats/rail.rs", 1),
    ("calls/video_view.rs", 1),
    ("calls/video_view/stage.rs", 1),
    // The composer's menus and toolbar toggles, and its multiline fields, which no component
    // covers (the draft has its own layout and styling).
    ("conversation/composer/mod.rs", 1),
    ("conversation/composer/show.rs", 2),
    // The draft in the large editor, laid out as the composer lays it out.
    ("conversation/composer/editor.rs", 2),
    ("conversation/composer/quick_manager.rs", 1),
    ("conversation/composer/toolbar.rs", 2),
    // Removable chips of the picked people, and a card's quick replies.
    ("groups/new_group.rs", 1),
    ("messages/card_actions.rs", 1),
    // The emoji of a reaction picker and the tabs of who reacted.
    ("messages/reactions.rs", 3),
    // A calendar's day cells.
    ("groups/group_tools/board.rs", 1),
    // The coloured call pills, drawn over the accent strip and the video.
    ("calls/call_bar.rs", 1),
];

/// The lines of `source` before its test module that use a stock control.
fn stock_uses(source: &str) -> Vec<(usize, String)> {
    let mut uses = Vec::new();
    let mut importing = false;
    let mut testing = false;
    // `lines` takes "\r\n" endings too, as a Windows checkout has.
    for (number, line) in source.lines().enumerate() {
        let line = line.trim();
        // An inline test module ends the file; `mod name;` under `cfg(test)` does not.
        if testing && line.starts_with("mod ") && line.ends_with('{') {
            break;
        }
        testing = line == "#[cfg(test)]";
        if line.starts_with("//") {
            continue;
        }
        importing |= line.starts_with("use egui::");
        let imported = importing
            && line
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| IMPORTS.contains(&word));
        if imported || STOCK.iter().any(|stock| line.contains(stock)) {
            uses.push((number + 1, line.to_owned()));
        }
        importing &= !line.ends_with(';');
    }
    uses
}

/// What is wrong with `file`, which has `uses` and may have `allowed` of them.
fn complaint(file: &str, uses: &[(usize, String)], allowed: usize) -> Option<String> {
    if uses.len() == allowed {
        return None;
    }
    let mut out = format!("src/{file}: {} uses, {allowed} allowed", uses.len());
    for (line, text) in uses {
        write!(out, "\n  src/{file}:{line}: {text}").expect("a string takes it");
    }
    Some(out)
}

/// The sources a guard reads: every file but the components and the tests. Paths relative to `src`, with "/" between the parts on Windows too.
fn sources() -> Vec<(String, String)> {
    fn read(root: &Path, dir: &Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).expect("the source folder") {
            let path = entry.expect("a source file").path();
            let file = path
                .strip_prefix(root)
                .expect("inside the source folder")
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                if file != "components" && !file.ends_with("tests") {
                    read(root, &path, found);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && !path
                    .file_stem()
                    .is_some_and(|stem| stem.to_string_lossy().ends_with("tests"))
            {
                let source = std::fs::read_to_string(&path).expect("a readable source file");
                found.push((file, source));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    read(&root, &root, &mut found);
    found
}

/// Where the files' uses differ from the counts `listed` allows them.
fn without_values_allowed(
    sources: Vec<(String, String)>,
    listed: &[(&str, usize)],
    uses: impl Fn(&str) -> Vec<(usize, String)>,
) -> Vec<String> {
    let mut found = Vec::new();
    for (name, _) in listed {
        if !sources.iter().any(|(file, _)| file == name) {
            found.push(format!("src/{name}: listed but not there"));
        }
    }
    for (file, source) in sources {
        let allowed = listed
            .iter()
            .find(|(name, _)| *name == file)
            .map_or(0, |(_, count)| *count);
        found.extend(complaint(&file, &uses(&source), allowed));
    }
    found.sort();
    found
}

#[test]
fn screens_use_the_shared_components() {
    let found = without_values_allowed(sources(), DELIBERATE, stock_uses);
    assert!(
        found.is_empty(),
        "egui's own controls and the list in src/ui_guard_tests.rs differ. Use the shared \
         component (docs/ui-components.md says which). If egui's control is meant, set the file's \
         count in DELIBERATE with the reason; after removing a use, lower it.\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_calls_and_imports() {
    let source = "use egui::{\n    Button, Ui,\n};\n// ui.button(\nfn f() { ui.button(\"a\"); }\n\
                  Button::primary(\"a\");\n#[cfg(test)]\nmod other_tests;\nui.checkbox(&mut a, b);\n\
                  #[cfg(test)]\nmod tests {\n    ui.checkbox()\n}\n";
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        let uses = stock_uses(&source);
        let lines: Vec<usize> = uses.iter().map(|u| u.0).collect();
        assert_eq!(lines, [2, 5, 9]);
        assert_eq!(complaint("a.rs", &uses, 3), None);
        let one_more = complaint("a.rs", &uses, 2).expect("one too many");
        assert!(one_more.contains("3 uses, 2 allowed"), "{one_more}");
        assert!(one_more.contains("src/a.rs:9:"), "{one_more}");
    }
}

/// Every decoder of a picture from outside goes through [`crate::picture`], which reads the
/// declared size before anything is allocated for it.
#[test]
fn pictures_are_decoded_only_in_the_picture_module() {
    const DECODERS: [&str; 7] = [
        "load_from_memory",
        "ImageReader::",
        "image::open(",
        "GifDecoder::new",
        "PngDecoder::new",
        "JpegDecoder::new",
        "WebPDecoder::new",
    ];
    const ALLOWED: [&str; 4] = [
        "zalor-ui/src/picture.rs",
        // Pictures built into the app.
        "zalor-ui/src/style/zalo_icons/mod.rs",
        // Frames of this computer's own camera.
        "zalo-call-media/src/video/camera.rs",
        "zalo-call-media/src/video/raw.rs",
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut folders = vec![root.join("crates"), root.join("apps")];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("the sources") {
            let path = entry.expect("an entry").path();
            let name = path.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                if !["/target", "/tests", "_tests", "/benches"]
                    .iter()
                    .any(|d| name.ends_with(d))
                {
                    folders.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs")
                || name.ends_with("tests.rs")
                || ALLOWED.iter().any(|a| name.ends_with(a))
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            // Tests at the end of a file build and read their own pictures.
            let product = text
                .split("#[cfg(test)]\nmod ")
                .next()
                .unwrap_or(&text)
                .split("#[cfg(test)]\r\nmod ")
                .next()
                .unwrap_or(&text);
            for decoder in DECODERS {
                if product.contains(decoder) {
                    found.push(format!("{name}: {decoder}"));
                }
            }
        }
    }
    assert_eq!(found, Vec::<String>::new());
}

/// Calls through which something leaves for other people.
const SENDS: [&str; 38] = [
    ".send_text(",
    ".send_rich(",
    ".send_sticker(",
    ".send_gif(",
    ".send_photos(",
    ".send_files(",
    ".send_videos(",
    ".send_video_files(",
    ".send_video_with_cover(",
    ".send_voice(",
    ".send_contact_card(",
    ".send_bank_card(",
    ".send_with_link(",
    ".send_marked(",
    ".send_from_my_docs(",
    ".send_friend_request(",
    ".send_paths(",
    ".send_as_files(",
    ".send_videos_at(",
    ".send_with_time(",
    ".send_held(",
    ".retry_send(",
    ".forward(",
    ".forward_many(",
    ".react(",
    ".vote(",
    ".add_option(",
    ".respond(",
    ".remind_task(",
    ".accept_friend_request(",
    ".accept_invite(",
    ".start_call(",
    ".start_video_call(",
    ".answer_call(",
    ".invite_to_group_call(",
    ".share_screen(",
    "ToolCommand::SharePoll",
    "Command::Send",
];

/// The lines of `source` before its test module that send. Each file that has some is listed,
/// with how many and why it may (docs/sending.md has what the user sees before each).
const SENDERS: &[(&str, usize)] = &[
    // Buttons that answer or ring, and the source picker of a shared screen.
    ("app/actions.rs", 3),
    // "Send to...": the files and the text, after its Send. A phone's call shortcut rings after
    // its question's Call.
    ("app/desktop.rs", 3),
    // A call asked for on a chat bubble, after the window's own "Call" question.
    ("app/handoff.rs", 2),
    // The call buttons, retry, a reaction, "Save to My Documents" and the forward dialog's Send.
    ("app/screens.rs", 10),
    // The picture and video editors' Send.
    ("attach/editing.rs", 3),
    // Behind the question (pasted, dropped, picked) and behind each dialog's own Send.
    ("attach/mod.rs", 15),
    // What the video look found, of files already confirmed, and its question's answer.
    ("attach/videos.rs", 7),
    // `self.forward` hands on what the list asked for; it sends nothing itself.
    ("chats/chat_list.rs", 1),
    // Friend request (dialog), accept, accept an invitation.
    ("contacts/mod.rs", 3),
    // The box's pasted pictures, on its Send.
    ("conversation/composer/action.rs", 1),
    // The box's Send, a sticker, GIF or own sticker pressed, a voice message's Send, the queue.
    ("conversation/composer/mod.rs", 8),
    // The box's Send with an urgency mark.
    ("conversation/composer/urgency.rs", 1),
    // Draws the gallery's forward dialog; it sends nothing itself.
    ("gallery/dialogs.rs", 1),
    // The group link, after its dialog's Send.
    ("groups/group_invite.rs", 1),
    // A vote, an added option, "Send again", join or decline.
    ("groups/group_tools/mod.rs", 4),
    // A task's "Remind".
    ("groups/todo_ui.rs", 1),
    // A card's button: official accounts at once, people behind a question.
    ("messages/card_actions.rs", 1),
    // The reply typed in a notification.
    ("shell/mod.rs", 1),
    // "Like" pressed on a notification: the notification goes, so it cannot be pressed twice.
    ("shell/mobile_notify.rs", 1),
    // Asks for a verification code; nothing to another person.
    ("account/password_ui.rs", 1),
];

fn send_uses(source: &str) -> Vec<(usize, String)> {
    let mut uses = Vec::new();
    let mut testing = false;
    for (number, line) in source.lines().enumerate() {
        let line = line.trim();
        if testing && line.starts_with("mod ") && line.ends_with('{') {
            break;
        }
        testing = line == "#[cfg(test)]";
        if !line.starts_with("//") && SENDS.iter().any(|send| line.contains(send)) {
            uses.push((number + 1, line.to_owned()));
        }
    }
    uses
}

#[test]
fn every_call_that_sends_is_on_the_list() {
    let found = without_values_allowed(sources(), SENDERS, send_uses);
    assert!(
        found.is_empty(),
        "The calls that send and the list in src/ui_guard_tests.rs differ. Content chosen in a \
         picker or dialog waits for Send; a sticker, GIF, like or reaction goes through \
         `front::one_press`. Set the file's count in SENDERS with the reason, and add a new \
         place to docs/sending.md.\n{}",
        found.join("\n")
    );
}
