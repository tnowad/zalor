//! The HTML pages: static, with their own styles, no script, nothing from the network. Light
//! and dark follow the reader's system; printing drops the page links.

use std::io::{self, Write};

use crate::entry::{Entry, FileEntry};
use crate::media::Class;
use crate::{Words, time};

/// Nothing is loaded from anywhere but the export itself, and nothing runs.
const CSP: &str = "default-src 'none'; img-src 'self' file:; media-src 'self' file:; \
                   style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#eef0f4;--card:#fff;--mine:#dbebff;--text:#14171c;\
--dim:#5f6773;--line:#d4d8df;--link:#0058c7}\
@media(prefers-color-scheme:dark){:root{--bg:#17191d;--card:#24272d;--mine:#1f3a5f;\
--text:#e8eaee;--dim:#a2a9b4;--line:#3a3f48;--link:#7ab4ff}}\
*{box-sizing:border-box}\
body{margin:0;background:var(--bg);color:var(--text);\
font:16px/1.45 system-ui,-apple-system,'Segoe UI',Roboto,'Noto Sans',sans-serif,\
'Apple Color Emoji','Segoe UI Emoji','Noto Color Emoji'}\
main{max-width:46rem;margin:0 auto;padding:1rem}\
h1,.who,blockquote b,li a,.react span{unicode-bidi:isolate}\
h1{font-size:1.3rem;margin:.2rem 0;overflow-wrap:anywhere}\
h2{font-size:.85rem;text-align:center;color:var(--dim);margin:1.2rem 0 .6rem}\
a{color:var(--link)}\
nav{display:flex;gap:1rem;justify-content:space-between;margin:1rem 0}\
.meta,.time{color:var(--dim);font-size:.8rem}\
.m{background:var(--card);border:1px solid var(--line);border-radius:.6rem;\
padding:.4rem .7rem;margin:.35rem 3rem .35rem 0;overflow:hidden;overflow-wrap:anywhere}\
.m.mine{background:var(--mine);margin:.35rem 0 .35rem 3rem}\
.who{font-weight:600;font-size:.85rem;margin-right:.5rem}\
.text{white-space:pre-wrap;unicode-bidi:plaintext}\
.sys{text-align:center;color:var(--dim);font-size:.85rem;margin:.5rem 1rem;\
white-space:pre-wrap;overflow:hidden;overflow-wrap:anywhere}\
blockquote{margin:.2rem 0;padding:.1rem .6rem;border-left:3px solid var(--line);\
color:var(--dim);font-size:.9rem;white-space:pre-wrap}\
img,video{display:block;max-width:100%;max-height:24rem;border-radius:.4rem;margin:.3rem 0}\
img.sticker{max-height:9rem}\
audio{display:block;max-width:100%;margin:.3rem 0}\
.file{margin:.2rem 0}\
.none{color:var(--dim);font-style:italic}\
.react{font-size:.85rem;color:var(--dim)}\
.react span{display:inline-block;border:1px solid var(--line);border-radius:1rem;\
padding:0 .5rem;margin:.2rem .3rem 0 0}\
@media print{:root{color-scheme:light;--bg:#fff;--card:#fff;--mine:#fff;--text:#000;\
--dim:#444;--line:#bbb;--link:#000}nav{display:none}main{max-width:none;padding:0}\
.m{break-inside:avoid}}";

/// `text` as it may stand in an element or a quoted attribute.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A relative path as a link: everything but plain characters is percent-encoded, so that a
/// file name is never read as a scheme, a query or a fragment.
pub(crate) fn href(path: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub(crate) fn head(out: &mut dyn Write, language: &str, title: &str) -> io::Result<()> {
    write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<main>\n",
        escape(language),
        escape(title)
    )
}

pub(crate) fn foot(out: &mut dyn Write) -> io::Result<()> {
    out.write_all(b"</main>\n</body>\n</html>\n")
}

/// The name of page `n` (from 1).
pub(crate) fn page_name(n: usize) -> String {
    if n == 1 {
        "index.html".to_owned()
    } else {
        format!("page-{n}.html")
    }
}

/// The links between pages.
pub(crate) fn nav(
    out: &mut dyn Write,
    words: &dyn Words,
    page: usize,
    more: bool,
    all_chats: bool,
) -> io::Result<()> {
    if page == 1 && !more && !all_chats {
        return Ok(());
    }
    out.write_all(b"<nav>")?;
    if page > 1 {
        write!(
            out,
            "<a href=\"{}\">{}</a>",
            page_name(page - 1),
            escape(&words.word("export.previous"))
        )?;
    } else {
        out.write_all(b"<span></span>")?;
    }
    if all_chats {
        write!(
            out,
            "<a href=\"../../index.html\">{}</a>",
            escape(&words.word("export.all_chats"))
        )?;
    }
    write!(
        out,
        "<span class=\"meta\">{} {page}</span>",
        escape(&words.word("export.page"))
    )?;
    if more {
        write!(
            out,
            "<a href=\"{}\">{}</a>",
            page_name(page + 1),
            escape(&words.word("export.next"))
        )?;
    } else {
        out.write_all(b"<span></span>")?;
    }
    out.write_all(b"</nav>\n")
}

fn file(out: &mut dyn Write, entry: &Entry, file: &FileEntry, words: &dyn Words) -> io::Result<()> {
    let key = match file.class {
        Class::Picture => "export.photo",
        Class::Video => "export.video",
        Class::Voice => "export.voice",
        Class::File => "export.file",
    };
    let label = if entry.kind == "sticker" {
        entry.text.clone()
    } else {
        words.word(key)
    };
    let Some(path) = &file.path else {
        let why = if file.withheld {
            format!(" ({})", words.word("export.sharing_blocked"))
        } else if file.missing {
            format!(" ({})", words.word("export.not_on_device"))
        } else {
            String::new()
        };
        let detail = file.detail();
        return writeln!(
            out,
            "<div class=\"file none\">[{}] {}{}</div>",
            escape(&label),
            escape(&detail),
            escape(&why)
        );
    };
    let path = href(path);
    let label = escape(&label);
    match file.class {
        Class::Picture if entry.kind == "sticker" => writeln!(
            out,
            "<img class=\"sticker\" loading=\"lazy\" src=\"{path}\" alt=\"{label}\">"
        ),
        Class::Picture => writeln!(
            out,
            "<a href=\"{path}\"><img loading=\"lazy\" src=\"{path}\" alt=\"{label}\"></a>"
        ),
        Class::Video => writeln!(
            out,
            "<video controls preload=\"none\" src=\"{path}\"></video>\
             <div class=\"file\"><a href=\"{path}\">{label}</a></div>"
        ),
        Class::Voice => writeln!(
            out,
            "<audio controls preload=\"none\" src=\"{path}\"></audio>\
             <div class=\"file\"><a href=\"{path}\">{label}</a></div>"
        ),
        Class::File => writeln!(
            out,
            "<div class=\"file\"><a href=\"{path}\" download>{}</a></div>",
            escape(&file.detail())
        ),
    }
}

/// The pages of one chat keep the day of the line before, for the day headings.
#[derive(Default)]
pub(crate) struct Html {
    day: Option<chrono::NaiveDate>,
}

impl Html {
    pub(crate) fn new_page(&mut self) {
        self.day = None;
    }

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
            writeln!(out, "<h2>{}</h2>", at.format("%Y-%m-%d"))?;
        }
        let time = at.format("%H:%M");
        if entry.system {
            return writeln!(
                out,
                "<div class=\"sys\">{} <span class=\"time\">{time}</span></div>",
                escape(&entry.text)
            );
        }
        writeln!(
            out,
            "<div class=\"m{}\"><div><span class=\"who\">{}</span><span class=\"time\">{time}</span></div>",
            if entry.mine { " mine" } else { "" },
            escape(&entry.sender)
        )?;
        if let Some((who, what)) = &entry.reply {
            writeln!(
                out,
                "<blockquote><b>{}</b>\n{}</blockquote>",
                escape(who),
                escape(what)
            )?;
        }
        if let Some(f) = &entry.file {
            file(out, entry, f, words)?;
        }
        if !entry.text.is_empty() && entry.kind != "sticker" {
            writeln!(out, "<div class=\"text\">{}</div>", escape(&entry.text))?;
        }
        if !entry.reactions.is_empty() {
            out.write_all(b"<div class=\"react\">")?;
            for (icon, count, who) in &entry.reactions {
                write!(
                    out,
                    "<span title=\"{}\">{} {count}</span>",
                    escape(&who.join(", ")),
                    escape(icon)
                )?;
            }
            out.write_all(b"</div>\n")?;
        }
        out.write_all(b"</div>\n")
    }
}
