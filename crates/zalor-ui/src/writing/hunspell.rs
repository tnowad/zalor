//! The part of Hunspell's dictionaries zalor needs: stems with flags, and the prefix and
//! suffix rules of the `.aff` file. Compounding is not read.

use std::collections::HashMap;

#[derive(Default)]
struct Rule {
    flag: String,
    cross: bool,
    strip: String,
    add: String,
    /// One set per character, `(negated, characters)`; `.` is a negated empty set.
    condition: Vec<(bool, Vec<char>)>,
}

impl Rule {
    fn fits(&self, stem: &str, suffix: bool) -> bool {
        let chars: Vec<char> = stem.chars().collect();
        let n = self.condition.len();
        if chars.len() < n {
            return false;
        }
        let from = if suffix { chars.len() - n } else { 0 };
        self.condition
            .iter()
            .zip(&chars[from..])
            .all(|((not, set), c)| set.contains(c) != *not)
    }
}

#[derive(Default)]
pub(crate) struct Dictionary {
    stems: HashMap<String, Vec<String>>,
    prefixes: Vec<Rule>,
    suffixes: Vec<Rule>,
    /// The `REP` table: likely mistakes.
    replacements: Vec<(String, String)>,
    /// The letters to try in suggestions (`TRY`).
    letters: String,
    needs_affix: Option<String>,
    forbidden: Option<String>,
}

impl Dictionary {
    fn has(&self, stem: &str, needed: &[&str]) -> bool {
        self.stems.get(stem).is_some_and(|f| {
            needed.iter().all(|n| f.iter().any(|x| x == n))
                && !self.forbidden.as_ref().is_some_and(|x| f.contains(x))
                && !(needed.is_empty() && self.needs_affix.as_ref().is_some_and(|x| f.contains(x)))
        })
    }

    fn with_suffix(&self, word: &str, prefix: Option<&Rule>) -> bool {
        self.suffixes.iter().any(|r| {
            if prefix.is_some() && !r.cross {
                return false;
            }
            let Some(rest) = word.strip_suffix(r.add.as_str()) else {
                return false;
            };
            let stem = format!("{rest}{}", r.strip);
            let mut needed = vec![r.flag.as_str()];
            needed.extend(prefix.map(|p| p.flag.as_str()));
            !stem.is_empty() && r.fits(&stem, true) && self.has(&stem, &needed)
        })
    }

    fn exact(&self, word: &str) -> bool {
        self.has(word, &[])
            || self.with_suffix(word, None)
            || self.prefixes.iter().any(|p| {
                word.strip_prefix(p.add.as_str()).is_some_and(|rest| {
                    let stem = format!("{}{rest}", p.strip);
                    !stem.is_empty()
                        && p.fits(&stem, false)
                        && (self.has(&stem, &[&p.flag])
                            || p.cross && self.with_suffix(&stem, Some(p)))
                })
            })
    }

    /// Whether `word` is spelled as the dictionary has it, or capitalised or shouted.
    pub(crate) fn check(&self, word: &str) -> bool {
        let word = word.replace('\u{2019}', "'");
        if self.exact(&word) {
            return true;
        }
        let lower = word.to_lowercase();
        let capital = word.chars().next().is_some_and(char::is_uppercase);
        capital && lower != word && self.exact(&lower)
    }

    pub(crate) fn suggestions(&self, word: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        if word.chars().count() > 30 {
            return found;
        }
        let mut add = |s: String| {
            if found.len() < 6 && s != word && !found.contains(&s) && self.check(&s) {
                found.push(s);
            }
        };
        for (from, to) in &self.replacements {
            for (at, _) in word.match_indices(from.as_str()) {
                add(format!("{}{to}{}", &word[..at], &word[at + from.len()..]));
            }
        }
        let chars: Vec<char> = word.chars().collect();
        let letters: Vec<char> = if self.letters.is_empty() {
            ('a'..='z').collect()
        } else {
            self.letters.chars().collect()
        };
        let join = |c: &[char]| c.iter().collect::<String>();
        for i in 0..chars.len().saturating_sub(1) {
            let mut c = chars.clone();
            c.swap(i, i + 1);
            add(join(&c));
        }
        for i in 0..chars.len() {
            let mut c = chars.clone();
            c.remove(i);
            add(join(&c));
        }
        for &l in &letters {
            for i in 0..=chars.len() {
                let mut c = chars.clone();
                c.insert(i, l);
                add(join(&c));
                if i < chars.len() {
                    let mut c = chars.clone();
                    c[i] = l;
                    add(join(&c));
                }
            }
        }
        found
    }
}

/// Reading the files: only where the system has dictionaries to read.
#[cfg(any(
    test,
    not(any(target_arch = "wasm32", target_os = "android", target_os = "windows"))
))]
mod read;
#[cfg(any(
    test,
    not(any(target_arch = "wasm32", target_os = "android", target_os = "windows"))
))]
pub(crate) use read::decode;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const AFF: &str = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz\n\
PFX U Y 1\nPFX U 0 un .\nSFX S Y 2\nSFX S y ies [^aeiou]y\nSFX S 0 s [^y]\n\
SFX D Y 1\nSFX D 0 ed [^y]\nREP 1\nREP f ph\n";
    pub(crate) const DIC: &str = "6\nhello\nparty/S\nlock/SDU\nphone/S\nParis\nthe\n";

    #[test]
    fn stems_and_affixes() {
        let d = Dictionary::parse(AFF, DIC);
        for ok in [
            "hello", "Hello", "HELLO", "parties", "locks", "unlocked", "unlock", "Paris",
        ] {
            assert!(d.check(ok), "{ok}");
        }
        for bad in ["helo", "partys", "unhello", "paris", "lockd"] {
            assert!(!d.check(bad), "{bad}");
        }
        assert_eq!(
            d.suggestions("fone").first().map(String::as_str),
            Some("phone")
        );
        assert!(d.suggestions("helo").contains(&"hello".to_owned()));
    }
}
