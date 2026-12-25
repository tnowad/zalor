//! Localisation: a key to string table per language.
//!
//! The strings live in `assets/lang/<code>.txt`, one `key = value` per line (`#` starts a comment
//! line; `\n` and `\\` are escapes; `{name}` is a placeholder filled by [`tf`]). English is the
//! reference and the fallback: a key missing from the current language shows the English text, and
//! a key missing from both shows the key itself. The tests (`tests/` below) check that both files
//! have the same keys and placeholders and that every `t("...")` in the sources exists.
//!
//! The language is process-wide ([`set_language`]) so the UI, the tray and the notifier thread all
//! follow the picker live. Tests that need a language use [`with_lang`], which only affects the
//! calling thread. [`Lang::En`] is the default until the app sets one; [`detect_system`] reads the
//! locale from the environment for the "System" choice.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// A language the interface is available in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    #[default]
    En,
    Vi,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::En, Self::Vi];

    /// The code stored in settings.
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Vi => "vi",
        }
    }

    /// The language's name in itself, for the picker.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Vi => "Tiếng Việt",
        }
    }

    /// `en`, `vi`, `vi_VN.UTF-8`, `en-US`, ... Anything else is `None`.
    pub fn from_code(code: &str) -> Option<Self> {
        let lang = code
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match lang.as_str() {
            "en" => Some(Self::En),
            "vi" => Some(Self::Vi),
            _ => None,
        }
    }

    fn table(self) -> &'static HashMap<&'static str, &'static str> {
        static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
        static VI: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
        match self {
            Self::En => EN.get_or_init(|| parse(Self::En.source())),
            Self::Vi => VI.get_or_init(|| parse(Self::Vi.source())),
        }
    }

    pub(crate) fn source(self) -> &'static str {
        match self {
            Self::En => include_str!("../assets/lang/en.txt"),
            Self::Vi => include_str!("../assets/lang/vi.txt"),
        }
    }
}

/// Parses a language file. Values with escapes are leaked once (the tables live for the process).
fn parse(source: &'static str) -> HashMap<&'static str, &'static str> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once(" = ")?;
            let value = if value.contains('\\') {
                &*Box::leak(unescape(value).into_boxed_str())
            } else {
                value
            };
            Some((key.trim(), value))
        })
        .collect()
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Keys of a language file, in file order, for the tests.
#[cfg(test)]
pub(crate) fn keys(lang: Lang) -> Vec<&'static str> {
    lang.source()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim()))
        .collect()
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// The language in use on this thread.
pub fn language() -> Lang {
    OVERRIDE.with(std::cell::Cell::get).unwrap_or_else(|| {
        if CURRENT.load(Ordering::Relaxed) == 1 {
            Lang::Vi
        } else {
            Lang::En
        }
    })
}

/// Switches the whole process to `lang`. The UI repaints on its next pass.
pub fn set_language(lang: Lang) {
    CURRENT.store(u8::from(lang == Lang::Vi), Ordering::Relaxed);
}

/// Runs `f` with `lang` on this thread only (tests).
pub fn with_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    let before = OVERRIDE.with(|o| o.replace(Some(lang)));
    let result = f();
    OVERRIDE.with(|o| o.set(before));
    result
}

/// The language the environment asks for (`LC_ALL`, `LC_MESSAGES`, `LANGUAGE`, `LANG`), else
/// English. `LANGUAGE` may list several (`vi:en`); the first one we have wins.
pub fn detect_system() -> Lang {
    let told = match SYSTEM.load(Ordering::Relaxed) {
        1 => Some(Lang::En),
        2 => Some(Lang::Vi),
        _ => None,
    };
    told.unwrap_or_else(|| detect_from(|var| std::env::var(var).ok()))
}

/// The system's language where the system says it while the app runs (Android), which counts
/// more than the environment read at start.
pub fn set_system_language(lang: Lang) {
    SYSTEM.store(if lang == Lang::Vi { 2 } else { 1 }, Ordering::Relaxed);
}

static SYSTEM: AtomicU8 = AtomicU8::new(0);

pub(crate) fn detect_from(env: impl Fn(&str) -> Option<String>) -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        let Some(value) = env(var).filter(|v| !v.is_empty() && v != "C" && v != "POSIX") else {
            continue;
        };
        if let Some(lang) = value.split(':').find_map(Lang::from_code) {
            return lang;
        }
        // A set variable that names another language decides: the user did not ask for ours.
        return Lang::En;
    }
    Lang::En
}

/// The text for `key` in the current language; the key itself if no language has it.
pub fn t(key: &'static str) -> &'static str {
    Lang::table(language())
        .get(key)
        .or_else(|| Lang::En.table().get(key))
        .copied()
        .unwrap_or(key)
}

/// [`t`] for a key known only at run time (the E2EE notices the backend sends as keys); the
/// text itself when no language has it.
pub fn t_dyn(key: &str) -> &str {
    Lang::table(language())
        .get(key)
        .or_else(|| Lang::En.table().get(key))
        .copied()
        .unwrap_or(key)
}

/// [`t`] with `{name}` placeholders replaced by `args`.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    fill(t(key), args)
}

/// `template` with its `{slots}` filled in one pass: a value that reads like a slot (a group
/// named "{actor}") stays as it is.
pub(crate) fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        let slot = args.iter().find_map(|(name, value)| {
            let after = rest.strip_prefix(name)?.strip_prefix('}')?;
            Some((after, value))
        });
        if let Some((after, value)) = slot {
            out.push_str(value);
            rest = after;
        } else {
            out.push('{');
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<String> {
        let mut found: Vec<String> = text
            .split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_owned()))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn both_languages_have_the_same_keys() {
        let en = keys(Lang::En);
        let vi = keys(Lang::Vi);
        let en_set: std::collections::BTreeSet<_> = en.iter().collect();
        let vi_set: std::collections::BTreeSet<_> = vi.iter().collect();
        assert_eq!(en.len(), en_set.len(), "duplicate key in en.txt");
        assert_eq!(vi.len(), vi_set.len(), "duplicate key in vi.txt");
        let missing_vi: Vec<_> = en_set.difference(&vi_set).collect();
        let missing_en: Vec<_> = vi_set.difference(&en_set).collect();
        assert!(missing_vi.is_empty(), "missing from vi.txt: {missing_vi:?}");
        assert!(missing_en.is_empty(), "missing from en.txt: {missing_en:?}");
    }

    /// Branches written side by side keep bringing the other word back.
    #[test]
    fn vietnamese_has_one_word_for_a_chat() {
        for key in keys(Lang::Vi) {
            let text = Lang::Vi.table().get(key).copied().unwrap_or_default();
            assert!(!text.to_lowercase().contains("hội thoại"), "{key}: {text}");
        }
    }

    #[test]
    fn no_empty_strings_and_placeholders_match() {
        for key in keys(Lang::En) {
            let en = Lang::En.table().get(key).copied().unwrap_or_default();
            let vi = Lang::Vi.table().get(key).copied().unwrap_or_default();
            assert!(!en.is_empty(), "{key} is empty in en.txt");
            assert!(!vi.is_empty(), "{key} is empty in vi.txt");
            assert_eq!(
                placeholders(en),
                placeholders(vi),
                "placeholders of {key} differ"
            );
        }
    }

    /// Every `t("key")` / `tf("key", ..)` in the sources names a key that exists.
    #[test]
    fn every_key_used_in_the_sources_exists() {
        let mut dirs = vec![
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/zalor/src"),
        ];
        let en = Lang::En.table();
        let mut used = 0;
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n.rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                for call in ["t(\"", "tf(\""] {
                    for (at, _) in source.match_indices(call) {
                        let before = source[..at].chars().next_back();
                        // `t(` as the end of a longer name (`format(`, `get(`) is not ours.
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let rest = &source[at + call.len()..];
                        let key = rest.split('"').next().unwrap();
                        if key.is_empty()
                            || !key.chars().all(|c| {
                                c.is_ascii_lowercase() || c == '.' || c == '_' || c.is_ascii_digit()
                            })
                        {
                            continue;
                        }
                        used += 1;
                        assert!(
                            en.contains_key(key),
                            "{}: translation key {key:?} is not in en.txt",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(used > 20, "found only {used} uses; is the scan broken?");
    }

    #[test]
    fn lookup_falls_back_and_formats() {
        with_lang(Lang::Vi, || {
            assert_eq!(t("lang.name"), "Tiếng Việt");
            assert_eq!(tf("time.minutes", &[("n", "5")]), "5 phút");
        });
        with_lang(Lang::En, || {
            assert_eq!(tf("time.minutes", &[("n", "5")]), "5 mins");
            assert_eq!(tf("time.minute", &[("n", "1")]), "1 min");
            assert_eq!(tf("time.hour", &[("n", "1")]), "1 hour");
            assert_eq!(tf("time.hours", &[("n", "3")]), "3 hours");
            assert_eq!(tf("time.day", &[("n", "1")]), "1 day");
            assert_eq!(tf("time.days", &[("n", "4")]), "4 days");
        });
        assert_eq!(t("no.such.key"), "no.such.key");
    }

    #[test]
    fn locale_detection() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |var: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == var)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(detect_from(env(&[("LANG", "vi_VN.UTF-8")])), Lang::Vi);
        assert_eq!(detect_from(env(&[("LANG", "en_US.UTF-8")])), Lang::En);
        assert_eq!(
            detect_from(env(&[("LANGUAGE", "vi:en"), ("LANG", "de_DE")])),
            Lang::Vi
        );
        assert_eq!(
            detect_from(env(&[("LC_ALL", "C"), ("LANG", "vi_VN")])),
            Lang::Vi
        );
        assert_eq!(
            detect_from(env(&[("LC_ALL", "fr_FR"), ("LANG", "vi_VN")])),
            Lang::En
        );
        assert_eq!(detect_from(env(&[])), Lang::En);
        assert_eq!(Lang::from_code("vi"), Some(Lang::Vi));
        assert_eq!(Lang::from_code("pt_BR"), None);
    }
}
