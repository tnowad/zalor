//! Writes the chats one after the other, one format at a time, so that nothing is held in
//! memory or in temporary files.

use std::io::{self, Write as _};
use std::sync::atomic::Ordering;

use zalor_model::{IncomingMessage, MessageBody};

use crate::entry::{Builder, initials, one_line};
use crate::html::{self, Html};
use crate::media::Plan;
use crate::sink::Sink;
use crate::text::Text;
use crate::{
    Chat, Options, Progress, Source, Summary, Target, Watch, Words, json, safe_name, time,
};

/// Writes one chat's `zalor-chat-export` JSON document to `out`, with no media: what
/// `zalor history --json` prints.
pub fn write_json(
    source: &dyn Source,
    words: &dyn Words,
    chat: &Chat,
    options: &Options,
    out: &mut dyn io::Write,
) -> io::Result<()> {
    let mut builder = Builder::new(source, chat, words, options, Plan::default());
    let ids = !options.initials;
    let title = if ids {
        one_line(&chat.name)
    } else {
        initials(&chat.name)
    };
    let id = ids.then(|| chat.id.as_str());
    let offset = options.offset;
    json::head(out, id, &title, chat.group, options.now, offset)?;
    let mut first = true;
    source.messages(&chat.id, &mut |m| {
        let ts = m.ts.millis();
        if is_update(m)
            || options.from.is_some_and(|f| ts < f)
            || options.to.is_some_and(|t| ts >= t)
        {
            return Ok(());
        }
        let entry = builder.entry(source, m);
        json::message(
            out,
            &entry,
            std::mem::replace(&mut first, false),
            ids,
            offset,
        )
    })?;
    json::foot(out)
}

/// A change to another message, which is no message of its own.
fn is_update(m: &IncomingMessage) -> bool {
    matches!(&m.body, MessageBody::Location(l) if l.update_of().is_some())
}

/// Messages between two progress reports.
const REPORT_EVERY: u64 = 500;

/// The last step of an export, which gives its files their names.
pub type Publish<'a> = dyn FnMut() -> io::Result<()> + 'a;

/// Writes `chats` to `target`. A failed or cancelled export ([`crate::is_cancelled`]) leaves
/// nothing behind.
pub fn run(
    source: &dyn Source,
    words: &dyn Words,
    chats: &[Chat],
    options: &Options,
    target: &Target,
    watch: Watch<'_>,
) -> io::Result<Summary> {
    run_committed(source, words, chats, options, target, watch, |publish| {
        publish()
    })
}

/// [`run`] where the export may still be refused at its end: `commit` runs `publish` while it
/// may, and else says why not (the account signed out). Nothing is left then.
pub fn run_committed(
    source: &dyn Source,
    words: &dyn Words,
    chats: &[Chat],
    options: &Options,
    target: &Target,
    watch: Watch<'_>,
    commit: impl FnOnce(&mut Publish<'_>) -> io::Result<()>,
) -> io::Result<Summary> {
    let mut run = Run {
        source,
        words,
        options,
        watch,
        sink: Sink::new(target)?,
        target,
        progress: Progress::default(),
        summary: Summary::default(),
    };
    let done = run
        .all(chats)
        .and_then(|()| commit(&mut || run.sink.publish()));
    match done {
        Ok(()) => Ok(run.summary),
        Err(e) => {
            run.sink.discard();
            Err(e)
        }
    }
}

struct Run<'a, 'w> {
    source: &'a dyn Source,
    words: &'a dyn Words,
    options: &'a Options,
    watch: Watch<'w>,
    sink: Sink,
    target: &'a Target,
    progress: Progress,
    summary: Summary,
}

impl Run<'_, '_> {
    fn check(&self) -> io::Result<()> {
        if self.watch.cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        Ok(())
    }

    fn all(&mut self, chats: &[Chat]) -> io::Result<()> {
        let many = chats.len() > 1;
        let mut listed = Vec::new();
        for (n, chat) in chats.iter().enumerate() {
            let title = self.title(chat);
            let dir = if many && self.neutral() {
                format!("chats/{:03}/", n + 1)
            } else if many {
                let name = safe_name(&title).replace('.', "_");
                // Windows drops a space at the end of a folder's name.
                format!("chats/{:03}-{}/", n + 1, name.trim_end())
            } else {
                String::new()
            };
            self.chat(chat, &title, &dir, many)?;
            listed.push((dir, title));
        }
        if many && self.options.formats.html {
            self.index(&listed)?;
        }
        self.check()?;
        self.sink.finish()?;
        (self.watch.progress)(self.progress);
        Ok(())
    }

    /// Whether file names say nothing of the chats: a zip with a password shows them, and
    /// initials were asked for so that names are not spread.
    fn neutral(&self) -> bool {
        self.options.initials
            || matches!(&self.target, Target::Zip { password: Some(p), .. } if !p.is_empty())
    }

    /// The chat's name as the export shows it.
    fn title(&self, chat: &Chat) -> String {
        let name = one_line(&chat.name);
        if self.options.initials {
            initials(&name)
        } else {
            name
        }
    }

    fn index(&mut self, chats: &[(String, String)]) -> io::Result<()> {
        self.sink.start("index.html", false)?;
        let title = self.words.word("export.all_chats");
        html::head(&mut self.sink, &self.words.language(), &title)?;
        writeln!(self.sink, "<h1>{}</h1>\n<ul>", html::escape(&title))?;
        for (dir, name) in chats {
            writeln!(
                self.sink,
                "<li><a href=\"{}\">{}</a></li>",
                html::href(&format!("{dir}index.html")),
                html::escape(name)
            )?;
        }
        self.sink.write_all(b"</ul>\n")?;
        html::foot(&mut self.sink)
    }

    /// One pass over the messages of `chat` in the range: `each` writes one.
    fn pass(
        &mut self,
        chat: &Chat,
        builder: &mut Builder<'_>,
        mut each: impl FnMut(
            &mut Sink,
            &mut Builder<'_>,
            &dyn Source,
            &IncomingMessage,
        ) -> io::Result<()>,
    ) -> io::Result<u64> {
        let Self {
            source,
            options,
            watch,
            sink,
            progress,
            ..
        } = self;
        let source: &dyn Source = *source;
        let mut count = 0;
        source.messages(&chat.id, &mut |m| {
            if watch.cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let ts = m.ts.millis();
            if is_update(m)
                || options.from.is_some_and(|f| ts < f)
                || options.to.is_some_and(|t| ts >= t)
            {
                return Ok(());
            }
            each(sink, builder, source, m)?;
            count += 1;
            progress.done += 1;
            if progress.done % REPORT_EVERY == 0 {
                (watch.progress)(*progress);
            }
            Ok(())
        })?;
        Ok(count)
    }

    fn chat(&mut self, chat: &Chat, title: &str, dir: &str, many: bool) -> io::Result<()> {
        let options = self.options;
        let words = self.words;
        let media = Plan::new(self.neutral());
        let mut builder = Builder::new(self.source, chat, words, options, media);
        let formats = options.formats;
        let offset = options.offset;
        let ids = !options.initials;
        let mut counted = None;
        if formats.html {
            let mut pages = Html::default();
            let (mut page, mut on_page) = (1, 0);
            let size = options.page_size.max(1);
            self.sink.start(&format!("{dir}index.html"), false)?;
            page_head(&mut self.sink, words, options, title, chat.protected)?;
            let count = self.pass(chat, &mut builder, |sink, builder, source, m| {
                // The next page begins only when there is something to put on it.
                if on_page == size {
                    html::nav(sink, words, page, true, many)?;
                    html::foot(sink)?;
                    page += 1;
                    on_page = 0;
                    pages.new_page();
                    sink.start(&format!("{dir}{}", html::page_name(page)), false)?;
                    page_head(sink, words, options, title, chat.protected)?;
                }
                let entry = builder.entry(source, m);
                on_page += 1;
                pages.message(sink, &entry, words, offset)
            })?;
            html::nav(&mut self.sink, words, page, false, many)?;
            writeln!(
                self.sink,
                "<p class=\"meta\">{}: {count}</p>",
                html::escape(&words.word("export.messages"))
            )?;
            html::foot(&mut self.sink)?;
            counted = Some(count);
        }
        if formats.text {
            let mut text = Text::default();
            self.sink.start(&format!("{dir}chat.txt"), false)?;
            writeln!(self.sink, "{title}")?;
            writeln!(
                self.sink,
                "{} {}",
                words.word("export.exported_on"),
                time::at(options.now, offset).format("%Y-%m-%d %H:%M")
            )?;
            let count = self.pass(chat, &mut builder, |sink, builder, source, m| {
                let entry = builder.entry(source, m);
                text.message(sink, &entry, words, offset)
            })?;
            counted = Some(count);
        }
        if formats.json {
            self.sink.start(&format!("{dir}chat.json"), false)?;
            let id = ids.then(|| chat.id.as_str());
            json::head(&mut self.sink, id, title, chat.group, options.now, offset)?;
            let mut first = true;
            let count = self.pass(chat, &mut builder, |sink, builder, source, m| {
                let entry = builder.entry(source, m);
                json::message(
                    sink,
                    &entry,
                    std::mem::replace(&mut first, false),
                    ids,
                    offset,
                )
            })?;
            json::foot(&mut self.sink)?;
            counted = Some(count);
        }
        self.summary.messages += counted.unwrap_or(0);
        self.summary.missing += builder.media.missing;
        self.summary.encrypted += builder.media.encrypted;
        self.media(dir, &builder.media)
    }

    fn media(&mut self, dir: &str, plan: &Plan) -> io::Result<()> {
        for (name, path) in &plan.copy {
            self.check()?;
            self.sink.start_received(&format!("{dir}media/{name}"))?;
            Plan::copy_file(path, &mut self.sink)?;
            self.summary.media += 1;
        }
        Ok(())
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

fn page_head(
    out: &mut Sink,
    words: &dyn Words,
    options: &Options,
    title: &str,
    protected: bool,
) -> io::Result<()> {
    html::head(out, &words.language(), title)?;
    writeln!(
        out,
        "<h1>{}</h1>\n<div class=\"meta\">{} {}</div>",
        html::escape(title),
        html::escape(&words.word("export.exported_on")),
        time::at(options.now, options.offset).format("%Y-%m-%d %H:%M")
    )?;
    if protected {
        writeln!(
            out,
            "<div class=\"meta\">{}</div>",
            html::escape(&words.word("export.sharing_blocked"))
        )?;
    }
    Ok(())
}
