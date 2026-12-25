//! The user guide (docs/guide) cannot go stale unnoticed: what it prints in bold is a word on
//! screen, and must be in the language file of the page's language.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::i18n::{Lang, keys, t, t_dyn, with_lang};
use crate::palette::PAGES;
use crate::settings_search::ENTRIES;

fn folder(lang: Lang) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/guide")
        .join(lang.code())
}

/// The pages of one language, by file name.
fn pages(lang: Lang) -> BTreeMap<String, String> {
    std::fs::read_dir(folder(lang))
        .expect("the guide's folder")
        .map(|entry| entry.expect("a page").path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .map(|path| {
            let name = path.file_name().expect("a name").to_string_lossy().into();
            (name, std::fs::read_to_string(&path).expect("read the page"))
        })
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The bold words of a page; a phrase may run over a line break.
fn quoted(page: &str) -> BTreeSet<String> {
    page.split("**").skip(1).step_by(2).map(one_line).collect()
}

/// Every text on screen in `lang`, with the keys that say it.
fn words(lang: Lang) -> BTreeMap<String, BTreeSet<&'static str>> {
    let mut words: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    with_lang(lang, || {
        for key in keys(lang) {
            words.entry(one_line(t_dyn(key))).or_default().insert(key);
        }
    });
    words
}

#[test]
fn the_guide_quotes_words_that_are_on_screen() {
    let mut wrong = Vec::new();
    for lang in Lang::ALL {
        let words = words(lang);
        let pages = pages(lang);
        assert!(!pages.is_empty(), "no pages for {}", lang.code());
        for (name, page) in &pages {
            assert!(
                page.matches("**").count() % 2 == 0,
                "{}/{name}: a bold mark is not closed",
                lang.code()
            );
            for label in quoted(page) {
                if !words.contains_key(&label) {
                    wrong.push(format!("{}/{name}: {label:?}", lang.code()));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "bold text in the guide that is not in the language file:\n{}",
        wrong.join("\n")
    );
}

/// A page and its translation name the same things: for each word quoted on one, the other
/// quotes what the same string says in its language.
#[test]
fn both_languages_of_the_guide_name_the_same_things() {
    let [en, vi] = [Lang::En, Lang::Vi].map(|lang| (lang, pages(lang), words(lang)));
    assert_eq!(
        en.1.keys().collect::<Vec<_>>(),
        vi.1.keys().collect::<Vec<_>>(),
        "a page is missing in one language"
    );
    let mut wrong = Vec::new();
    for (from, to) in [(&en, &vi), (&vi, &en)] {
        for (name, page) in &from.1 {
            let other = quoted(&to.1[name]);
            for label in quoted(page) {
                let Some(keys) = from.2.get(&label) else {
                    continue;
                };
                let there: Vec<String> =
                    with_lang(to.0, || keys.iter().map(|k| one_line(t_dyn(k))).collect());
                if !there.iter().any(|text| other.contains(text)) {
                    wrong.push(format!(
                        "{}/{name} quotes {label:?}; {} does not quote any of {there:?}",
                        from.0.code(),
                        to.0.code()
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The chains of bold words joined by ">", as `**Settings** > **General**`.
fn paths(page: &str) -> Vec<Vec<String>> {
    let line = one_line(page);
    let parts: Vec<&str> = line.split("**").collect();
    let mut found: Vec<Vec<String>> = Vec::new();
    let mut chain: Vec<String> = Vec::new();
    // Odd parts are bold; the even part between two of them says whether they are joined.
    for i in (1..parts.len()).step_by(2) {
        chain.push(parts[i].to_owned());
        if parts.get(i + 1).is_none_or(|between| between.trim() != ">") {
            if chain.len() > 1 {
                found.push(std::mem::take(&mut chain));
            }
            chain.clear();
        }
    }
    found
}

/// A path to a setting names a page of the settings, and then something on that page.
#[test]
fn every_path_to_a_setting_leads_there() {
    let mut wrong = Vec::new();
    let mut seen = 0;
    for lang in Lang::ALL {
        with_lang(lang, || {
            for (name, page) in pages(lang) {
                for path in paths(&page) {
                    if path[0] != t("rail.settings") {
                        continue;
                    }
                    seen += 1;
                    let at = PAGES.iter().find(|(_, key)| t(key) == path[1]);
                    let ok = at.is_some_and(|(page, _)| {
                        path[2..].iter().all(|label| {
                            ENTRIES
                                .iter()
                                .any(|(key, on)| on == page && t(key) == label)
                        })
                    });
                    if !ok {
                        wrong.push(format!("{}/{name}: {}", lang.code(), path.join(" > ")));
                    }
                }
            }
        });
    }
    assert!(seen > 10, "the paths are not found: {seen}");
    assert!(wrong.is_empty(), "no such setting:\n{}", wrong.join("\n"));
}
