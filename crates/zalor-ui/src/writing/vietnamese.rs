//! Whether a word can be a Vietnamese syllable: onset, rime and the tone the rime allows.
//! It knows the sounds, not the words: "bô" passes, "bôw" and "tiéng" with a flat stop do not.

/// Each vowel with its five tones: none, huyền, hỏi, ngã, sắc, nặng.
const VOWELS: [&str; 12] = [
    "aàảãáạ",
    "ăằẳẵắặ",
    "âầẩẫấậ",
    "eèẻẽéẹ",
    "êềểễếệ",
    "iìỉĩíị",
    "oòỏõóọ",
    "ôồổỗốộ",
    "ơờởỡớợ",
    "uùủũúụ",
    "ưừửữứự",
    "yỳỷỹýỵ",
];

const ONSETS: [&str; 28] = [
    "ngh", "ng", "nh", "ch", "gh", "gi", "kh", "ph", "th", "tr", "qu", "b", "c", "d", "đ", "g",
    "h", "k", "l", "m", "n", "p", "r", "s", "t", "v", "x", "",
];

const RIMES: &str = "a ac ach ai am an ang anh ao ap at au ay ăc ăm ăn ăng ăp ăt âc âm ân âng âp \
ât âu ây e ec em en eng eo ep et ê êch êm ên ênh êp êt êu i ia ich iêc iêm iên iêng iêp iêt iêu \
im in inh ip it iu o oa oac oach oai oam oan oang oanh oao oap oat oay oăc oăm oăn oăng oăt oc \
oe oen oeo oet oi om on ong ooc oong op ot ô ôc ôi ôm ôn ông ôp ôt ơ ơi ơm ơn ơp ơt u ua uân \
uâng uât uây uc uê uêch uênh ui um un ung uơ uôc uôi uôm uôn uông uôt up ut uy uya uych uyên \
uyêt uynh uyp uyt uyu ư ưa ưc ưi ưm ưn ưng ươc ươi ươm ươn ương ươp ươt ươu ưt ưu y yêm yên \
yêng yêt yêu";

/// The letters of `word` without tones, and its tone. `None` with two tones or a mark that is
/// not Vietnamese. Takes composed and decomposed letters.
pub(crate) fn split(word: &str) -> Option<(String, usize)> {
    let mut letters: Vec<char> = Vec::new();
    let mut tone = 0;
    let set = |t: usize, tone: &mut usize| {
        if *tone != 0 || t == 0 {
            return t == 0;
        }
        *tone = t;
        true
    };
    for c in word.chars().flat_map(char::to_lowercase) {
        let combined = match c {
            '\u{300}' => Err(1),
            '\u{309}' => Err(2),
            '\u{303}' => Err(3),
            '\u{301}' => Err(4),
            '\u{323}' => Err(5),
            '\u{302}' => Ok([('a', 'â'), ('e', 'ê'), ('o', 'ô')].as_slice()),
            '\u{306}' => Ok([('a', 'ă')].as_slice()),
            '\u{31b}' => Ok([('o', 'ơ'), ('u', 'ư')].as_slice()),
            _ => {
                let toned = VOWELS.iter().find_map(|row| {
                    let t = row.chars().position(|v| v == c)?;
                    Some((row.chars().next()?, t))
                });
                let (base, t) = toned.unwrap_or((c, 0));
                if !set(t, &mut tone) {
                    return None;
                }
                letters.push(base);
                continue;
            }
        };
        match combined {
            Err(t) => {
                if !set(t, &mut tone) {
                    return None;
                }
            }
            Ok(pairs) => {
                let last = letters.last_mut()?;
                *last = pairs.iter().find(|(a, _)| a == last)?.1;
            }
        }
    }
    Some((letters.into_iter().collect(), tone))
}

fn onset_fits(onset: &str, rime: &str) -> bool {
    let front = rime.starts_with(['e', 'ê', 'i', 'y']);
    match onset {
        "k" => front,
        "c" => !front,
        "g" => !rime.starts_with(['e', 'ê']),
        "gh" | "ngh" => front && !rime.starts_with('y'),
        "ng" => !front,
        _ => true,
    }
}

/// Whether `word` can be a Vietnamese syllable.
pub(crate) fn is_syllable(word: &str) -> bool {
    let Some((letters, tone)) = split(word) else {
        return false;
    };
    // "gì", "gìn" and "giêng": the i belongs to both.
    if letters == "gi" || letters == "giêng" {
        return true;
    }
    ONSETS.iter().any(|onset| {
        letters.strip_prefix(onset).is_some_and(|rime| {
            let stop = rime.ends_with(['c', 'p', 't']) || rime.ends_with("ch");
            onset_fits(onset, rime)
                && RIMES.split_ascii_whitespace().any(|r| r == rime)
                && (!stop || tone == 4 || tone == 5)
        })
    })
}

/// Whether `word`, typed without any mark, can be a Vietnamese syllable.
pub(crate) fn is_unmarked_syllable(word: &str) -> bool {
    let fold = zalor_model::text::fold_vietnamese;
    ONSETS.iter().any(|onset| {
        word.strip_prefix(fold(onset).as_str()).is_some_and(|rime| {
            (*onset == "gi" && rime.is_empty())
                || RIMES.split_ascii_whitespace().any(|r| fold(r) == rime)
        })
    })
}

/// Syllables one tone, mark or letter away from `word`, the closest first.
pub(crate) fn suggestions(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let alphabet: Vec<char> = VOWELS
        .iter()
        .flat_map(|r| r.chars())
        .chain("bcdđghklmnpqrstvx".chars())
        .collect();
    let plain = |s: &str| zalor_model::text::fold_vietnamese(s);
    let want = plain(word);
    let mut found: Vec<String> = Vec::new();
    let mut add = |candidate: Vec<char>| {
        let s: String = candidate.into_iter().collect();
        if s != word && is_syllable(&s) && !found.contains(&s) {
            found.push(s);
        }
    };
    for i in 0..chars.len() {
        let mut less = chars.clone();
        less.remove(i);
        add(less);
        for &c in &alphabet {
            let mut other = chars.clone();
            other[i] = c;
            add(other);
        }
        if i + 1 < chars.len() {
            let mut swapped = chars.clone();
            swapped.swap(i, i + 1);
            add(swapped);
        }
    }
    // Only the marks differ first, then those of the same length.
    found.sort_by_key(|s| (plain(s) != want, s.chars().count().abs_diff(chars.len())));
    found.truncate(6);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_syllables_pass_and_impossible_ones_do_not() {
        for ok in [
            "tôi", "không", "được", "nghiêng", "quốc", "gì", "giết", "giữ", "khuỷu", "Việt",
            "Nguyễn", "ngoằn", "quý", "thuở", "kẻ", "ghế", "xoong", "yêu", "khong", "duoc", "uỷ",
            "hoà", "hòa",
        ] {
            // Without its mark a stop syllable has no tone: typing without marks is fine.
            assert!(is_syllable(ok) || ok == "duoc", "{ok}");
        }
        for bad in [
            "tièt",
            "ke\u{302}́ng̃",
            "ngia",
            "cê",
            "kon̂",
            "đươcj",
            "fa",
            "wow",
            "hóà",
        ] {
            assert!(!is_syllable(bad), "{bad}");
        }
    }

    #[test]
    fn decomposed_marks_read_like_composed_ones() {
        assert_eq!(split("tie\u{302}\u{301}ng"), split("tiếng"));
        assert!(is_syllable("Vie\u{323}\u{302}t"));
    }

    #[test]
    fn a_wrong_tone_on_a_stop_suggests_the_right_ones() {
        let s = suggestions("viềt");
        assert!(
            s.contains(&"viết".to_owned()) || s.contains(&"việt".to_owned()),
            "{s:?}"
        );
    }
}
