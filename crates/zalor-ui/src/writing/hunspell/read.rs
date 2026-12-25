//! Reads a `.aff` and `.dic` file into a [`Dictionary`].

use std::collections::HashMap;

use super::{Dictionary, Rule};

/// Most stems and rules taken from a file.
const MAX_STEMS: usize = 500_000;
const MAX_RULES: usize = 20_000;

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
}
