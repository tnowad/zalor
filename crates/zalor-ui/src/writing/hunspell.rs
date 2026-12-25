//! The part of Hunspell's dictionaries zalor needs: stems with flags, and the prefix and
//! suffix rules of the `.aff` file. Compounding is not read.

use std::collections::HashMap;

/// Most stems and rules taken from a file.
const MAX_STEMS: usize = 500_000;
const MAX_RULES: usize = 20_000;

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

#[derive(Clone, Copy, Default)]
enum FlagKind {
    #[default]
    Char,
    Long,
    Number,
}

fn flags(kind: FlagKind, text: &str) -> Vec<String> {
    match kind {
        FlagKind::Char => text.chars().map(String::from).collect(),
        FlagKind::Long => {
            let c: Vec<char> = text.chars().collect();
            c.chunks(2).map(|p| p.iter().collect()).collect()
        }
        FlagKind::Number => text.split(',').map(str::to_owned).collect(),
    }
}

fn condition(text: &str) -> Vec<(bool, Vec<char>)> {
    if text == "." {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '.' => out.push((true, Vec::new())),
            '[' => {
                let mut set: Vec<char> = chars.by_ref().take_while(|c| *c != ']').collect();
                let not = set.first() == Some(&'^');
                if not {
                    set.remove(0);
                }
                out.push((not, set));
            }
            c => out.push((false, vec![c])),
        }
    }
    out
}

/// The text of a dictionary file: UTF-8, else read as Latin-1.
#[cfg_attr(test, allow(dead_code, reason = "tests read no system files"))]
pub(crate) fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect())
}

impl Dictionary {
    pub(crate) fn parse(aff: &str, dic: &str) -> Self {
        let mut d = Self::default();
        let mut kind = FlagKind::Char;
        let mut aliases: Vec<String> = Vec::new();
        let mut crosses: HashMap<(bool, String), bool> = HashMap::new();
        for line in aff.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts.as_slice() {
                ["FLAG", "long", ..] => kind = FlagKind::Long,
                ["FLAG", "num", ..] => kind = FlagKind::Number,
                ["TRY", letters, ..] => d.letters = letters.chars().take(64).collect(),
                ["NEEDAFFIX", flag, ..] => d.needs_affix = Some((*flag).to_owned()),
                ["FORBIDDENWORD", flag, ..] => d.forbidden = Some((*flag).to_owned()),
                ["AF", value, ..] => aliases.push((*value).to_owned()),
                ["REP", from, to, ..] if d.replacements.len() < 200 => {
                    let clean = |s: &str| s.trim_matches(['^', '$']).replace('_', " ");
                    d.replacements.push((clean(from), clean(to)));
                }
                [side @ ("PFX" | "SFX"), flag, cross @ ("Y" | "N"), _count] => {
                    crosses.insert((*side == "SFX", (*flag).to_owned()), *cross == "Y");
                }
                [side @ ("PFX" | "SFX"), flag, strip, add, rest @ ..] => {
                    let suffix = *side == "SFX";
                    let rules = if suffix {
                        &mut d.suffixes
                    } else {
                        &mut d.prefixes
                    };
                    if rules.len() < MAX_RULES {
                        let zero = |s: &str| if s == "0" { "" } else { s }.to_owned();
                        rules.push(Rule {
                            flag: (*flag).to_owned(),
                            cross: crosses.get(&(suffix, (*flag).to_owned())) == Some(&true),
                            strip: zero(strip),
                            add: zero(add.split('/').next().unwrap_or_default()),
                            condition: condition(rest.first().unwrap_or(&".")),
                        });
                    }
                }
                _ => {}
            }
        }
        // The first `AF` line is the count.
        if !aliases.is_empty() {
            aliases.remove(0);
        }
        for line in dic.lines().skip(1).take(MAX_STEMS) {
            let entry = line.split(['\t', ' ']).next().unwrap_or_default();
            if entry.is_empty() {
                continue;
            }
            let (word, f) = entry.split_once('/').unwrap_or((entry, ""));
            let f = match f.parse::<usize>() {
                Ok(n) if !aliases.is_empty() => {
                    aliases.get(n.wrapping_sub(1)).map_or("", String::as_str)
                }
                _ => f,
            };
            d.stems
                .entry(word.to_owned())
                .or_default()
                .extend(flags(kind, f));
        }
        d
    }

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
