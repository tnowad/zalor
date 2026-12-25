//! An installed Tesseract (Apache-2.0), run as a program: the picture goes in through its
//! standard input and the words come back on its standard output, so nothing is written to
//! disk and nothing native is linked.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::engine::{Cancel, Engine, Error, Info, Picture};
use crate::page::{Line, Page, Rect, Word};

/// The most output taken: far more than a full page of text.
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// The most words and the longest word kept.
const MAX_WORDS: usize = 20_000;
const MAX_WORD: usize = 200;
/// Words Tesseract is less sure of than this (of 100) are noise more often than not.
const MIN_CONFIDENCE: f32 = 30.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tesseract {
    program: PathBuf,
    /// Its `-l` argument: `vie`, `eng` or both.
    languages: &'static str,
}

/// The languages to ask for, of those installed.
fn choose(installed: &HashSet<&str>) -> Option<&'static str> {
    match (installed.contains("vie"), installed.contains("eng")) {
        (true, true) => Some("vie+eng"),
        (true, false) => Some("vie"),
        (false, true) => Some("eng"),
        (false, false) => None,
    }
}

/// Only absolute folders of `PATH` (and the usual place of the Windows installer): a program
/// in the current folder is never run.
fn candidates() -> Vec<PathBuf> {
    let name = if cfg!(windows) {
        "tesseract.exe"
    } else {
        "tesseract"
    };
    let mut found: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(|path| std::env::split_paths(path).collect::<Vec<_>>())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .collect();
    if cfg!(windows) {
        found.extend(
            std::env::var_os("ProgramFiles")
                .map(|d| PathBuf::from(d).join("Tesseract-OCR").join(name)),
        );
    } else if cfg!(target_os = "macos") {
        // An app started from Finder has no Homebrew folder in its `PATH`.
        found.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(|d| Path::new(d).join(name)));
    }
    found
}

fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stderr(Stdio::null());
    // One thread: several of them spin against each other and take longer.
    command.env("OMP_THREAD_LIMIT", "1");
    #[cfg(windows)]
    {
        // No console window.
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    }
    command
}

impl Tesseract {
    /// The installed one, when it has a language zalor uses.
    pub fn find() -> Option<Self> {
        candidates()
            .into_iter()
            .filter(|p| p.is_file())
            .find_map(Self::at)
    }

    /// The program at `program`, when it runs and has a language zalor uses.
    pub fn at(program: impl Into<PathBuf>) -> Option<Self> {
        let program = program.into();
        let mut run = command(&program);
        run.arg("--list-langs")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let child = run.spawn().ok()?;
        let soon = Instant::now() + Duration::from_secs(10);
        let out = finish(child, &Cancel::default(), soon).ok()?;
        let text = String::from_utf8_lossy(&out);
        let languages = choose(&text.lines().map(str::trim).collect())?;
        Some(Self { program, languages })
    }
}

/// Waits for `child` and returns what it printed; kills it on cancel or at `deadline`.
fn finish(mut child: Child, cancel: &Cancel, deadline: Instant) -> Result<Vec<u8>, Error> {
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut out);
        }
        out
    });
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(status)) => break Err(Error::Engine(format!("tesseract ended with {status}"))),
            Ok(None) => {}
            Err(e) => break Err(Error::Engine(format!("tesseract: {e}"))),
        }
        if cancel.is_cancelled() {
            break Err(Error::Cancelled);
        }
        if Instant::now() >= deadline {
            break Err(Error::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if ended.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // Ends once the process is gone and the pipe closed.
    let out = reader.join().unwrap_or_default();
    ended.map(|()| out)
}

/// Its TSV output: `level page block par line word left top width height conf text`, words at
/// level 5.
fn parse(tsv: &str, width: u32, height: u32) -> Page {
    let mut page = Page::default();
    let mut current = None;
    let mut words = 0;
    for row in tsv.lines() {
        let f: Vec<&str> = row.splitn(12, '\t').collect();
        let [
            level,
            page_no,
            block,
            par,
            line,
            _,
            left,
            top,
            w,
            h,
            conf,
            text,
        ] = f[..]
        else {
            continue;
        };
        let text = text.trim();
        if level != "5"
            || text.is_empty()
            || conf.parse::<f32>().map_or(true, |c| c < MIN_CONFIDENCE)
        {
            continue;
        }
        let (Ok(left), Ok(top), Ok(w), Ok(h)) = (left.parse(), top.parse(), w.parse(), h.parse())
        else {
            continue;
        };
        let at = (page_no, block, par, line);
        if current != Some(at) {
            page.lines.push(Line::default());
            current = Some(at);
        }
        if let Some(line) = page.lines.last_mut() {
            line.words.push(Word {
                text: text.chars().take(MAX_WORD).collect(),
                rect: Rect::pixels(left, top, w, h, width, height),
            });
        }
        words += 1;
        if words == MAX_WORDS {
            break;
        }
    }
    page
}

impl Engine for Tesseract {
    fn info(&self) -> Info {
        Info {
            name: "Tesseract",
            vietnamese: self.languages.starts_with("vie"),
        }
    }

    fn read(&self, picture: &Picture, cancel: &Cancel, deadline: Instant) -> Result<Page, Error> {
        let (width, height) = picture.grey.dimensions();
        let mut run = command(&self.program);
        // Page segmentation 3: columns and blocks found, no orientation model needed.
        run.args(["stdin", "stdout", "-l", self.languages, "--psm", "3", "tsv"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = run
            .spawn()
            .map_err(|e| Error::Engine(format!("tesseract: {e}")))?;
        let mut data = format!("P5\n{width} {height}\n255\n").into_bytes();
        data.extend_from_slice(picture.grey.as_raw());
        let stdin = child.stdin.take();
        // On its own thread: the program may print before it has read everything.
        let writer = std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // A killed program closes the pipe; its end says what went wrong.
                let _ = stdin.write_all(&data);
            }
        });
        let out = finish(child, cancel, deadline);
        let _ = writer.join();
        Ok(parse(&String::from_utf8_lossy(&out?), width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_grouped_by_line_and_noise_is_dropped() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
            4\t1\t1\t1\t1\t0\t0\t0\t100\t10\t-1\t\n\
            5\t1\t1\t1\t1\t1\t10\t5\t20\t10\t96.5\tXin\n\
            5\t1\t1\t1\t1\t2\t40\t5\t20\t10\t91\tchào\n\
            5\t1\t1\t1\t1\t3\t70\t5\t20\t10\t4\t~\n\
            5\t1\t1\t1\t2\t1\t10\t25\t900\t10\t88\tbạn\n\
            5\tbad row\n";
        let page = parse(tsv, 100, 50);
        assert_eq!(page.text(), "Xin chào\nbạn");
        let first = page.words().next().unwrap().rect;
        assert!((first.x - 0.1).abs() < 1e-6 && (first.y - 0.1).abs() < 1e-6);
        // A box past the edge is cut.
        let wide = page.lines[1].words[0].rect;
        assert!((wide.x + wide.w - 1.0).abs() < 1e-6);
    }

    #[test]
    fn vietnamese_is_asked_for_first() {
        let langs = |l: &[&'static str]| choose(&l.iter().copied().collect());
        assert_eq!(langs(&["eng", "osd", "vie"]), Some("vie+eng"));
        assert_eq!(langs(&["eng"]), Some("eng"));
        assert_eq!(langs(&["vie"]), Some("vie"));
        assert_eq!(langs(&["deu", "osd"]), None);
    }

    #[test]
    fn a_program_that_is_not_there_is_no_engine() {
        assert_eq!(Tesseract::at("/nonexistent/tesseract"), None);
    }

    /// A program that never ends is killed on cancel and at the deadline.
    #[cfg(unix)]
    #[test]
    fn a_run_is_cancelled_and_timed_out() {
        let sleep = || {
            Command::new("sleep")
                .arg("600")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let cancel = Cancel::default();
        let late = Instant::now() + Duration::from_secs(600);
        assert_eq!(
            finish(sleep(), &cancel, Instant::now()),
            Err(Error::TimedOut)
        );
        cancel.cancel();
        assert_eq!(finish(sleep(), &cancel, late), Err(Error::Cancelled));
    }
}
