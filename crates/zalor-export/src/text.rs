//! `chat.txt`. Only a line of the export starts a line: what a message holds is indented.

use std::io::{self, Write};

use crate::entry::Entry;
use crate::{Words, time};

const INDENT: &str = "        ";

/// `text` with every line after the first indented.
fn indented(text: &str) -> String {
    text.split(['\n', '\u{2028}', '\u{2029}', '\u{b}', '\u{c}', '\u{85}'])
        .collect::<Vec<_>>()
        .join(&format!("\n{INDENT}"))
}

#[derive(Default)]
pub(crate) struct Text {
    day: Option<chrono::NaiveDate>,
}

impl Text {
    pub(crate) fn message(
        &mut self,
        out: &mut dyn Write,
        entry: &Entry,
        words: &dyn Words,
        offset: Option<i32>,
    ) -> io::Result<()> {
        let at = time::at(entry.ts, offset);
        if self.day != Some(at.date_naive()) {
            self.day = Some(at.date_naive());
            writeln!(out, "\n=== {} ===", at.format("%Y-%m-%d"))?;
        }
        let time = at.format("%H:%M");
        if entry.system {
            return writeln!(out, "[{time}] * {}", indented(&entry.text));
        }
        write!(out, "[{time}] {}:", entry.sender)?;
        if let Some((who, what)) = &entry.reply {
            write!(
                out,
                "\n{INDENT}> {who}: {}\n{INDENT}",
                indented(what).replace(INDENT, &format!("{INDENT}> "))
            )?;
        } else {
            out.write_all(b" ")?;
        }
        let mut body = Vec::new();
        if let Some(file) = &entry.file {
            let key = match file.class {
                crate::media::Class::Picture => "export.photo",
                crate::media::Class::Video => "export.video",
                crate::media::Class::Voice => "export.voice",
                crate::media::Class::File => "export.file",
            };
            let mut line = if entry.kind == "sticker" {
                format!("[{}]", entry.text)
            } else {
                format!("[{}]", words.word(key))
            };
            let detail = file.detail();
            if !detail.is_empty() {
                line = format!("{line} {detail}");
            }
            if let Some(path) = &file.path {
                line = format!("{line} <{path}>");
            } else if file.withheld {
                line = format!("{line} ({})", words.word("export.sharing_blocked"));
            } else if file.missing {
                line = format!("{line} ({})", words.word("export.not_on_device"));
            }
            body.push(line);
        }
        if !entry.text.is_empty() && entry.kind != "sticker" {
            body.push(entry.text.clone());
        }
        writeln!(out, "{}", indented(&body.join("\n")))?;
        if !entry.reactions.is_empty() {
            let all: Vec<String> = entry
                .reactions
                .iter()
                .map(|(icon, count, who)| format!("{icon} {count} ({})", who.join(", ")))
                .collect();
            writeln!(
                out,
                "{INDENT}{}: {}",
                words.word("export.reactions"),
                all.join(", ")
            )?;
        }
        Ok(())
    }
}
