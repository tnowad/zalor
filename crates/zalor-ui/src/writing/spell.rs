//! Spelling on this device only: the system's Hunspell dictionary for English and a syllable
//! check for Vietnamese. Words get a quiet underline; a right click or a long press offers
//! corrections and the personal dictionary. Nothing is checked while an input method composes,
//! nor the word the caret is in, and no text leaves the device.

use std::ops::Range;
use std::sync::OnceLock;

use egui::text::CCursor;
use egui::{Id, Ui};

use super::hunspell::Dictionary;
use super::vietnamese;

/// Characters checked at most, and underlines drawn.
const MAX_CHECKED: usize = 20_000;
const MAX_MARKS: usize = 200;

/// Where Linux and macOS keep Hunspell dictionaries. Windows and Android have none to read.
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "windows")))]
#[cfg_attr(test, allow(dead_code, reason = "tests read no system files"))]
fn read_system() -> Option<Dictionary> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("DICPATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = &home {
        dirs.push(home.join(".local/share/hunspell"));
        dirs.push(home.join("Library/Spelling"));
    }
    dirs.extend(
        [
            "/usr/share/hunspell",
            "/usr/local/share/hunspell",
            "/usr/share/myspell",
            "/usr/share/myspell/dicts",
            "/Library/Spelling",
        ]
        .map(Into::into),
    );
    let read = |path: std::path::PathBuf| {
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() < 16 << 20);
        small
            .then(|| std::fs::read(path).ok())
            .flatten()
            .map(super::hunspell::decode)
    };
    ["en_US", "en_GB", "en_AU", "en_CA", "en"]
        .iter()
        .find_map(|name| {
            dirs.iter().find_map(|dir| {
                let aff = read(dir.join(format!("{name}.aff")))?;
                let dic = read(dir.join(format!("{name}.dic")))?;
                Some(Dictionary::parse(&aff, &dic))
            })
        })
}

/// The English dictionary, once it has been read on its own thread.
fn english() -> Option<&'static Dictionary> {
    static ENGLISH: OnceLock<Option<Dictionary>> = OnceLock::new();
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "android",
        target_os = "windows",
        test
    )))]
    {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            let spawned = std::thread::Builder::new()
                .name("zalor-dictionary".into())
                .spawn(|| {
                    let _ = ENGLISH.set(read_system());
                });
            if let Err(e) = spawned {
                log::warn!("cannot read the dictionary: {e}");
            }
        });
    }
    ENGLISH.get().and_then(Option::as_ref)
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic() || ('\u{300}'..='\u{36f}').contains(&c)
}

/// The words of `text` that are worth checking, as character ranges. Left out: anything next to
/// digits or in an address, a name (capitalised inside a sentence), an abbreviation, single
/// letters and what is in `skip` (mentions).
fn words(text: &str, skip: &[Range<usize>]) -> Vec<(Range<usize>, String)> {
    let chars: Vec<char> = text.chars().take(MAX_CHECKED).collect();
    let mut out = Vec::new();
    let mut at = 0;
    let mut sentence_start = true;
    while at < chars.len() {
        // A run without white space: an address or a code is left alone as a whole.
        if chars[at].is_whitespace() {
            sentence_start |= chars[at] == '\n';
            at += 1;
            continue;
        }
        let end = (at..chars.len())
            .find(|&i| chars[i].is_whitespace())
            .unwrap_or(chars.len());
        let run = &chars[at..end];
        let inner = |m: char| {
            run.iter()
                .enumerate()
                .any(|(i, c)| *c == m && i + 1 < run.len() && (i > 0 || m == '@'))
        };
        let code = run.iter().any(char::is_ascii_digit)
            || inner('.')
                && !run
                    .windows(2)
                    .all(|w| w[0] != '.' || !w[1].is_alphanumeric())
            || ['@', '_', '\\', '='].iter().any(|&m| inner(m))
            || run
                .first()
                .is_some_and(|c| matches!(c, '/' | ':' | ';' | '#'));
        let mut i = at;
        while i < end {
            if !is_letter(chars[i]) {
                sentence_start |= matches!(chars[i], '.' | '!' | '?');
                i += 1;
                continue;
            }
            let start = i;
            while i < end
                && (is_letter(chars[i])
                    || matches!(chars[i], '\'' | '\u{2019}')
                        && chars.get(i + 1).is_some_and(|c| c.is_alphabetic()))
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let capital = chars[start].is_uppercase();
            let shouted = chars[start + 1..i].iter().any(|c| c.is_uppercase());
            let name = capital && !sentence_start;
            sentence_start = false;
            if !code
                && i - start > 1
                && !shouted
                && !name
                && !skip.iter().any(|s| s.start < i && start < s.end)
            {
                out.push((start..i, word));
            }
        }
        at = end;
    }
    out
}

/// Whether `word` is fine: the person's own, English, or a possible Vietnamese syllable
/// (typing without marks counts). Without an English dictionary only words with Vietnamese
/// marks are judged.
fn fine(word: &str, own: &[String], dictionary: Option<&Dictionary>) -> bool {
    let same = |w: &str| zalor_model::text::nfc(w).to_lowercase();
    let lower = same(word);
    if own.iter().any(|w| same(w) == lower) {
        return true;
    }
    if dictionary.is_some_and(|d| d.check(word)) {
        return true;
    }
    if vietnamese::is_syllable(word) {
        return true;
    }
    if word.is_ascii() {
        // "duoc" and "viet": typed without any mark.
        return dictionary.is_none() || vietnamese::is_unmarked_syllable(&lower);
    }
    false
}

/// The misspelled words of `text`, but for the one the caret (`typing`) is in.
pub(crate) fn misspelled(
    text: &str,
    own: &[String],
    skip: &[Range<usize>],
    typing: Option<usize>,
) -> Vec<(Range<usize>, String)> {
    let dictionary = english();
    words(text, skip)
        .into_iter()
        .filter(|(r, _)| typing.is_none_or(|c| c < r.start || c > r.end))
        .filter(|(_, w)| !fine(w, own, dictionary))
        .take(MAX_MARKS)
        .collect()
}

fn suggestions(word: &str) -> Vec<String> {
    let english = english().map_or_else(Vec::new, |d| d.suggestions(word));
    let vietnamese = vietnamese::suggestions(&word.to_lowercase());
    let (first, second) = if word.is_ascii() {
        (english, vietnamese)
    } else {
        (vietnamese, english)
    };
    let mut out = first;
    out.extend(second);
    out.dedup();
    out.truncate(6);
    out
}

/// The verdicts of the last text, so that an unchanged one is not checked again.
#[derive(Clone, Default)]
struct Cache {
    key: u64,
    marks: Vec<(Range<usize>, String)>,
}

/// What the menu of a marked word led to.
pub(crate) enum Choice {
    Replace(Range<usize>, String),
    Add(String),
    TurnOff,
}

#[derive(Clone)]
struct Menu {
    range: Range<usize>,
    word: String,
    pos: egui::Pos2,
    options: Vec<String>,
}

/// Underlines the misspelled words over a text edit that has just been drawn, and runs the
/// menu of a right-clicked one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decorate(
    ui: &Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    own: &[String],
    skip: &[Range<usize>],
    composing: bool,
) -> Option<Choice> {
    let response = &output.response.response;
    let menu_id = response.id.with("spell-menu");
    if composing {
        ui.data_mut(|d| d.remove::<Menu>(menu_id));
        return None;
    }
    let typing = response
        .has_focus()
        .then(|| output.cursor_range.map(|r| r.primary.index.0))
        .flatten();
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (text, own, skip, typing, english().is_some()).hash(&mut h);
        h.finish() | 1
    };
    let cache_id = response.id.with("spell-cache");
    let mut cache: Cache = ui.data(|d| d.get_temp(cache_id)).unwrap_or_default();
    if cache.key != key {
        cache = Cache {
            key,
            marks: misspelled(text, own, skip, typing),
        };
        ui.data_mut(|d| d.insert_temp(cache_id, cache.clone()));
    }
    let color = crate::theme::palette(ui).error.gamma_multiply(0.7);
    let galley = &output.galley;
    let painter = ui.painter().with_clip_rect(output.text_clip_rect);
    let asked = (response.secondary_clicked() || response.long_touched())
        .then(|| response.interact_pointer_pos())
        .flatten();
    for (range, word) in &cache.marks {
        let a = galley.pos_from_cursor(CCursor::new(range.start));
        let b = galley.pos_from_cursor(CCursor::new(range.end));
        let at = output.galley_pos.to_vec2();
        // A word broken over two rows is marked to the end of its first.
        let right = if (a.min.y - b.min.y).abs() < 1.0 {
            b.min.x
        } else {
            galley.rect.right()
        };
        let y = a.max.y + at.y - 1.0;
        dotted(&painter, a.min.x + at.x, right + at.x, y, color);
        let area = egui::Rect::from_min_max(a.min + at, egui::pos2(right, a.max.y) + at);
        let area = egui::Rect::from_min_max(area.min, egui::pos2(right + at.x, area.max.y));
        if let Some(pos) = asked
            && area.expand(2.0).contains(pos)
        {
            ui.data_mut(|d| {
                d.insert_temp(
                    menu_id,
                    Menu {
                        range: range.clone(),
                        word: word.clone(),
                        pos,
                        options: suggestions(word),
                    },
                );
            });
        }
    }
    menu(ui, menu_id, text, asked.is_some())
}

fn dotted(painter: &egui::Painter, from: f32, to: f32, y: f32, color: egui::Color32) {
    let mut x = from + 1.0;
    while x < to {
        painter.circle_filled(egui::pos2(x, y), 1.0, color);
        x += 4.0;
    }
}

fn menu(ui: &Ui, id: Id, text: &str, opening: bool) -> Option<Choice> {
    let menu: Menu = ui.data(|d| d.get_temp(id))?;
    let now: String = text
        .chars()
        .skip(menu.range.start)
        .take(menu.range.len())
        .collect();
    let mut choice = None;
    let mut close = now != menu.word;
    let area = egui::Area::new(id.with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos)
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(240.0);
                let row = |ui: &mut Ui, label: &str| {
                    crate::components::button::Button::text(label)
                        .show(ui)
                        .clicked()
                };
                for option in &menu.options {
                    if row(ui, option) {
                        let option = matching_case(&menu.word, option);
                        choice = Some(Choice::Replace(menu.range.clone(), option));
                    }
                }
                if menu.options.is_empty() {
                    crate::components::note::muted(ui, crate::i18n::t("writing.no_suggestions"));
                }
                ui.separator();
                if row(ui, crate::i18n::t("writing.add_word")) {
                    choice = Some(Choice::Add(menu.word.clone()));
                }
                if row(ui, crate::i18n::t("writing.spell_off_here")) {
                    choice = Some(Choice::TurnOff);
                }
            });
        });
    let outside = !opening && area.response.clicked_elsewhere();
    close |= choice.is_some() || outside || ui.input(|i| i.key_pressed(egui::Key::Escape));
    if close {
        ui.data_mut(|d| d.remove::<Menu>(id));
    }
    choice
}

fn matching_case(old: &str, new: &str) -> String {
    let mut chars = new.chars();
    match (old.chars().next(), chars.next()) {
        (Some(o), Some(n)) if o.is_uppercase() => n.to_uppercase().chain(chars).collect(),
        _ => new.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writing::hunspell::tests::{AFF, DIC};

    fn marked(text: &str) -> Vec<String> {
        let d = Dictionary::parse(AFF, DIC);
        words(text, &[])
            .into_iter()
            .map(|(_, w)| w)
            .filter(|w| !fine(w, &[], Some(&d)))
            .collect()
    }

    #[test]
    fn names_addresses_codes_and_both_languages_are_left_alone() {
        assert_eq!(
            marked("hello Mình đi www.zfoo.vn a@bqz.com abc123 NASA :qqd /wq"),
            Vec::<String>::new()
        );
        assert_eq!(
            marked("xin chao, khong duoc dau. hello parties"),
            Vec::<String>::new()
        );
        assert_eq!(
            marked("hellp there. Qwzt tiềt"),
            ["hellp", "there", "Qwzt", "tiềt"]
        );
    }

    #[test]
    fn the_word_being_typed_is_not_marked() {
        let at = |caret| misspelled("tiềt wow", &[], &[], Some(caret)).len();
        assert_eq!(at(4), 0, "at its end");
        assert_eq!(at(8), 1);
        let own = ["tiềt".to_owned()];
        assert!(misspelled("tiềt", &own, &[], None).is_empty());
    }
}
