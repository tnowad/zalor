//! The second half of the guard: font sizes, spacing, radii and colours come from
//! [`crate::tokens`] or the palette, not from numbers written where they are drawn, nor from a
//! `const` of the screen's own that holds one.

use std::collections::{HashMap, HashSet};

use super::{sources, without_values_allowed};

/// Calls that take a font size, a gap or a radius, and which of their arguments it is.
const CALLS: [(&str, &[usize]); 16] = [
    (".size(", &[0]),
    ("FontId::proportional(", &[0]),
    ("FontId::monospace(", &[0]),
    ("FontId::new(", &[0]),
    ("semibold(", &[0]),
    ("regular(", &[0]),
    ("add_space(", &[0]),
    ("Margin::same(", &[0]),
    ("Margin::symmetric(", &[0, 1]),
    ("inner_margin(", &[0]),
    ("outer_margin(", &[0]),
    ("CornerRadius::same(", &[0]),
    ("CornerRadius::from(", &[0]),
    ("corner_radius(", &[0]),
    ("rect_filled(", &[1]),
    ("rect_stroke(", &[1]),
];

/// Spacing set by assignment.
const ASSIGNED: [&str; 4] = [
    "item_spacing",
    "button_padding",
    "spacing_mut().indent",
    "spacing.indent",
];

/// Values that are data, or that belong to one drawing only: the file and how many of them. A
/// count that differs fails, so a new value in one of these files is caught too.
const DATA: &[(&str, usize)] = &[
    // The sign-in page: its measured gaps, the wordmark and the pale tint behind it.
    ("account/login.rs", 4),
    ("app/mod.rs", 1),
    // The colour the drawing tools put into a picture, and the pixel arithmetic of editing one.
    ("attach/dialogs.rs", 1),
    ("attach/edit_ops.rs", 3),
    ("attach/editor.rs", 5),
    // Chat label colours as the server sends them, and the grey for one it cannot read.
    ("chats/chat_list_menu.rs", 2),
    // The two letters of "@A", which must fit a badge.
    ("chats/noti_center.rs", 1),
    // The welcome page's illustration.
    ("chats/welcome.rs", 22),
    // Rich-text colours, which a message carries.
    ("conversation/composer/format.rs", 2),
    ("conversation/composer/styled.rs", 1),
    // The chat backgrounds one picks from: colours and gradient stops.
    ("conversation/chat_bg.rs", 31),
    // Chart series.
    ("groups/group_admin/analyzer.rs", 3),
    // The avatar palette and the badges on an avatar.
    ("media/avatar/mod.rs", 37),
    // A QR code is black on white to scan.
    ("media/qr.rs", 2),
    // The yellow that marks a found message.
    ("messages/log_extras.rs", 1),
    // A colour per file type.
    ("messages/message_log/file_card.rs", 2),
    // The poll icon's green.
    ("messages/message_log/notice.rs", 1),
    // The radius that makes a one-line notice a capsule.
    ("messages/message_log/paint.rs", 1),
    // The quote bar and the block beside it: corners of one shape, under the smallest radius.
    ("messages/message_parts.rs", 4),
    // The colours a card names in its own markup.
    ("messages/widget_card/parse.rs", 8),
    // Pixels of emoji drawn here.
    ("stickers/emoji_art/raster.rs", 1),
    // The app's own gradient, and recolouring Zalo's icons.
    ("style/brand.rs", 3),
    ("style/zalo_icons/mod.rs", 1),
    // The white a sent sticker arrives on (a JPEG has nothing clear).
    ("stickers/maker/mod.rs", 1),
];

/// Struct literals whose fields are gaps or radii.
const LITERALS: [&str; 2] = ["Margin {", "CornerRadius {"];

/// Sizes a file names for its own drawing (a `const` holding a number, given to one of
/// [`CALLS`]): the file and how many of its calls take one. A size that a token covers takes the
/// token instead.
const NAMED: &[(&str, usize)] = &[
    // The gap between the rail's tiles.
    ("app/screens.rs", 1),
    // The header's measured top, less the frame's own margin.
    ("chats/chat_list.rs", 2),
    // The composer's text box, taller above than below.
    ("conversation/composer/show.rs", 2),
    // Half a height, which rounds the ends.
    ("conversation/last_pos.rs", 1),
    // The header's tool buttons sit closer than any gap.
    ("conversation/mod.rs", 1),
    // The poll form's measured column.
    ("groups/group_tools/poll_form.rs", 3),
    // Half a height, which rounds the ends of a pill.
    ("messages/message_log/paint.rs", 4),
    // A lone emoji, drawn large.
    ("messages/message_log/text.rs", 1),
    // The urgency mark's icon, between the small and the usual one.
    ("messages/urgency_ui.rs", 1),
    // The emoji grid's measured margin.
    ("stickers/emoji_picker/mod.rs", 1),
];

/// `source` with comments, strings and the inline test module blanked, byte for byte.
fn masked(source: &str) -> String {
    let mut out = source.as_bytes().to_vec();
    let mut blank = |from: usize, to: usize| {
        for byte in &mut out[from..to] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let bytes = source.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let end = if rest.starts_with(b"//") {
            at + rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())
        } else if rest.starts_with(b"/*") {
            source[at + 2..]
                .find("*/")
                .map_or(bytes.len(), |e| at + e + 4)
        } else if rest.starts_with(b"r\"") || rest.starts_with(b"r#") {
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            if rest.get(1 + hashes) != Some(&b'"') {
                // A raw identifier, such as `r#type`.
                at += 1 + hashes;
                continue;
            }
            let close = format!("\"{}", "#".repeat(hashes));
            let from = at + 2 + hashes;
            source[from..]
                .find(&close)
                .map_or(bytes.len(), |e| from + e + close.len())
        } else if rest.starts_with(b"'\"'") {
            at + 3
        } else if rest[0] == b'"' {
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end += 1 + usize::from(bytes[end] == b'\\');
            }
            (end + 1).min(bytes.len())
        } else {
            at += 1;
            continue;
        };
        blank(at, end);
        at = end;
    }
    let mut testing = false;
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if testing && trimmed.starts_with("mod ") && trimmed.ends_with('{') {
            blank(start, bytes.len());
            break;
        }
        testing = trimmed == "#[cfg(test)]";
        start += line.len();
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The top-level arguments of the call whose `(` is at `open`, as ranges.
fn arguments(code: &str, open: usize) -> Vec<(usize, usize)> {
    let (mut depth, mut start, mut found) = (0_usize, open + 1, Vec::new());
    for (at, byte) in code.bytes().enumerate().skip(open) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if !code[start..at].trim().is_empty() {
                        found.push((start, at));
                    }
                    break;
                }
            }
            b',' if depth == 1 => {
                found.push((start, at));
                start = at + 1;
            }
            _ => {}
        }
    }
    found
}

/// Whether `text` is a number other than zero.
fn is_value(text: &str) -> bool {
    let text = text.trim().trim_start_matches('-');
    text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .trim_end_matches("f32")
            .replace('_', "")
            .parse::<f32>()
            .is_ok_and(|value| value != 0.0)
}

/// Where the expression `code[from..to]` writes a number: all of it, a branch of it, or a part
/// of a `vec2`.
fn numbers(code: &str, from: usize, to: usize, found: &mut Vec<usize>) {
    let text = &code[from..to];
    let trimmed = text.trim();
    let at = from + (text.len() - text.trim_start().len());
    if is_value(trimmed) {
        found.push(at);
    } else if trimmed.starts_with("if ") || trimmed.starts_with("match ") {
        for (open, _) in text.match_indices(['{', '>']) {
            let branch = &text[open + 1..];
            let end = branch.find([',', '}', '{']).unwrap_or(branch.len());
            if is_value(&branch[..end]) {
                found.push(from + open + 1);
            }
        }
    } else if let Some(open) = trimmed
        .strip_prefix("egui::")
        .unwrap_or(trimmed)
        .starts_with("vec2(")
        .then(|| text.find("vec2(").map(|i| from + i + 4))
        .flatten()
    {
        for (from, to) in arguments(code, open) {
            numbers(code, from, to, found);
        }
    }
}

/// The expressions of `code` that give a font size, a gap or a radius.
fn drawn(code: &str) -> Vec<(usize, usize)> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (call, which) in CALLS {
        for (at, _) in code.match_indices(call) {
            let before = &code[..at];
            if call.starts_with(char::is_alphabetic) && before.ends_with(word)
                || before.trim_end().ends_with("fn")
            {
                continue;
            }
            // Controls have a `.size(` of their own, which is no font size.
            if call == ".size(" {
                let near = &before[before.floor_char_boundary(at.saturating_sub(600))..];
                if near.rfind("IconButton").max(near.rfind("Spinner")) > near.rfind("RichText") {
                    continue;
                }
            }
            let arguments = arguments(code, at + call.len() - 1);
            for &index in which {
                found.extend(arguments.get(index));
            }
        }
    }
    for name in ASSIGNED {
        for (at, _) in code.match_indices(name) {
            let mut rest = &code[at + name.len()..];
            rest = rest
                .strip_prefix(".x")
                .or_else(|| rest.strip_prefix(".y"))
                .unwrap_or(rest)
                .trim_start();
            rest = rest.strip_prefix('+').unwrap_or(rest);
            if let Some(value) = rest.strip_prefix('=').filter(|v| !v.starts_with('=')) {
                let from = code.len() - value.len();
                let to = from + value.find(';').unwrap_or(value.len());
                found.push((from, to));
            }
        }
    }
    for literal in LITERALS {
        for (at, _) in code.match_indices(literal) {
            for (from, to) in arguments(code, at + literal.len() - 1) {
                if let Some(colon) = code[from..to].find(':') {
                    found.push((from + colon + 1, to));
                }
            }
        }
    }
    found
}

/// The constants `code` declares: each name and whether its value is a written number.
fn constants(code: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    for (at, _) in code.match_indices("const ") {
        let rest = &code[at + "const ".len()..];
        let Some((declaration, _)) = rest.split_once(';') else {
            continue;
        };
        let Some((name, value)) = declaration.split_once('=') else {
            continue;
        };
        let name = name.split(':').next().unwrap_or_default().trim();
        let value = value.trim();
        let pair = value.trim_start_matches("egui::").strip_prefix("vec2(");
        let numeric = is_value(value)
            || pair.is_some_and(|inside| inside.trim_end_matches(')').split(',').any(is_value));
        if !name.is_empty() && !name.contains(char::is_whitespace) {
            found.push((name.to_owned(), numeric));
        }
    }
    found
}

/// The names that stand for a written number in `file`: a name is the file's own constant if it
/// declares one, else its folder's, else any file's.
fn number_names(file: &str, declared: &[(String, Vec<(String, bool)>)]) -> HashSet<String> {
    let folder = |path: &str| {
        path.rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .to_owned()
    };
    let mut found: HashMap<&str, (u8, bool)> = HashMap::new();
    for (other, constants) in declared {
        let near = match () {
            () if other == file => 2,
            () if folder(other) == folder(file) => 1,
            () => 0,
        };
        for (name, numeric) in constants {
            let entry = found.entry(name).or_insert((near, *numeric));
            if near > entry.0 {
                *entry = (near, *numeric);
            } else if near == entry.0 {
                entry.1 |= *numeric;
            }
        }
    }
    found
        .into_iter()
        .filter(|(_, (_, numeric))| *numeric)
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// Where `code` gives one of `names` as a font size, a gap or a radius.
fn named_uses(code: &str, names: &HashSet<String>) -> Vec<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (from, to) in drawn(code) {
        let mut at = from;
        for part in code[from..to].split_inclusive(|c: char| !word(c)) {
            let name = part.trim_end_matches(|c: char| !word(c));
            // `text::BODY` and `u8::MAX` are not the screen's own.
            let owner = code[..at]
                .strip_suffix("::")
                .map(|path| &path[path.rfind(|c: char| !word(c)).map_or(0, |i| i + 1)..]);
            let foreign = matches!(
                owner,
                Some("text" | "space" | "pad" | "radius" | "size" | "u8" | "i8" | "f32")
            );
            if !foreign && names.contains(name) {
                found.push(at);
            }
            at += part.len();
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// Where `code` (already [`masked`]) writes a value that a token or the palette should give.
fn value_uses(code: &str) -> Vec<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (from, to) in drawn(code) {
        numbers(code, from, to, &mut found);
    }
    for colour in ["Color32::", "hex_color!(", "rgb(0x"] {
        for (at, _) in code.match_indices(colour) {
            let rest = &code[at + colour.len()..];
            let name = &rest[..rest.find(|c: char| !word(c)).unwrap_or(rest.len())];
            let written = match colour {
                "rgb(0x" => !code[..at].ends_with(word),
                "Color32::" => {
                    name.starts_with("from_")
                        || name == "hex"
                        || name.len() > 1
                            && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                            && !["TRANSPARENT", "PLACEHOLDER"].contains(&name)
                }
                _ => true,
            };
            if written {
                found.push(at);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The sources but the two files that define the values.
fn screens() -> Vec<(String, String)> {
    let mut read = sources();
    let palettes = ["style/contrast.rs", "style/theme.rs", "style/tokens.rs"];
    read.retain(|(file, _)| !palettes.contains(&file.as_str()));
    read
}

/// The line number and text of each of `places` in `code`, the masked form of `source`.
fn lines_at(source: &str, code: &str, places: Vec<usize>) -> Vec<(usize, String)> {
    let lines: Vec<&str> = source.lines().collect();
    places
        .into_iter()
        .map(|at| {
            let line = code[..at].matches('\n').count();
            (line + 1, lines[line].trim().to_owned())
        })
        .collect()
}

#[test]
fn screens_take_their_values_from_tokens() {
    let found = without_values_allowed(screens(), DATA, |source| {
        let code = masked(source);
        lines_at(source, &code, value_uses(&code))
    });
    assert!(
        found.is_empty(),
        "values written where they are drawn and the list in src/ui_guard_tests/values.rs \
         differ. Take them from crate::tokens or the palette (docs/ui-components.md). If a value \
         is data, set the file's count in DATA with the reason; after removing one, lower it.\n{}",
        found.join("\n")
    );
}

#[test]
fn screens_do_not_hide_sizes_in_constants_of_their_own() {
    let read = screens();
    let declared: Vec<_> = read
        .iter()
        .map(|(file, source)| (file.clone(), constants(&masked(source))))
        .collect();
    let mut found = read
        .into_iter()
        .flat_map(|(file, source)| {
            let names = number_names(&file, &declared);
            let allowed: Vec<_> = NAMED
                .iter()
                .filter(|(name, _)| *name == file)
                .copied()
                .collect();
            without_values_allowed(vec![(file, source)], &allowed, |source| {
                let code = masked(source);
                lines_at(source, &code, named_uses(&code, &names))
            })
        })
        .collect::<Vec<_>>();
    found.sort();
    for (name, _) in NAMED {
        assert!(
            declared.iter().any(|(file, _)| file == name),
            "src/{name}: listed but not there"
        );
    }
    assert!(
        found.is_empty(),
        "sizes a screen names itself and the list in src/ui_guard_tests/values.rs differ. Take \
         the token (docs/ui-components.md), also as the constant's value. If the size belongs to \
         one drawing only, set the file's count in NAMED; after removing one, lower it.\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_written_values() {
    let code = masked(
        "ui.add_space(8.0);\nui.add_space(space::M);\nadd_space(0.0);\n\
         RichText::new(\"13.0\").size(if a { 12.0 } else { text::BODY });\n\
         IconButton::new(x).size(28.0);\nui.spacing_mut().item_spacing = vec2(space::M, 4.0);\n\
         p.rect_filled(r, 3, Color32::WHITE);\n// Color32::BLACK\nColor32::TRANSPARENT;\n\
         #[cfg(test)]\nmod tests {\n    Color32::RED;\n}\n",
    );
    let lines: Vec<usize> = value_uses(&code)
        .into_iter()
        .map(|at| code[..at].matches('\n').count() + 1)
        .collect();
    assert_eq!(lines, [1, 4, 6, 7, 7]);
    // Windows line endings, struct literals, block comments and raw strings.
    let code = masked(
        "let a = r#\"add_space(\"#;\r\n/* add_space(2.0) */\r\nMargin {\r\n    left: 4,\r\n    \
         right: pad::M,\r\n};\r\nconst GAP: f32 = 8.0;\r\nui.add_space(GAP * 2.0);\r\n\
         ui.add_space(space::GAP);\r\n",
    );
    let line = |at: usize| code[..at].matches('\n').count() + 1;
    let lines: Vec<usize> = value_uses(&code).into_iter().map(line).collect();
    assert_eq!(lines, [4]);
    let names = number_names("a.rs", &[("a.rs".to_owned(), constants(&code))]);
    let lines: Vec<usize> = named_uses(&code, &names).into_iter().map(line).collect();
    assert_eq!(lines, [8]);
}
