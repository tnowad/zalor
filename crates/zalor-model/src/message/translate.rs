//! "Translate" on a text message (PC's Zalo AI "manual translate",
//! `/api/aifeatures/translate/v1/manual`). It is the one AI translation that needs no zCloud
//! plan: auto-translate and suggestions while typing are gated on a paid account and are not
//! offered.
//!
//! The PC picks the source language with a model in the page; here [`detect`] reads the script
//! and the Vietnamese diacritics, so Vietnamese typed without them counts as English.
//!
//! The text of a voice message, asked from Zalo AI (PC `STR_VOICE_TO_TEXT_*`).

use crate::ids::ConvId;

/// A language the translator knows (`SUPPORTED_LANGUAGES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransLang {
    Vi,
    En,
    ZhHans,
    Ko,
}

impl TransLang {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Vi => "vi",
            Self::En => "en",
            Self::ZhHans => "zh-hans",
            Self::Ko => "ko",
        }
    }

    /// What a `source` text can be translated to, the default first (`SUPPORTED_PAIRS`).
    pub fn targets(source: Self) -> &'static [Self] {
        match source {
            Self::Vi => &[Self::En, Self::ZhHans, Self::Ko],
            _ => &[Self::Vi],
        }
    }
}

/// Letters only Vietnamese has (lower case).
const VIETNAMESE: &str = "ăâđêôơưàảãạáằẳẵặắầẩẫậấèẻẽẹéềểễệếìỉĩịíòỏõọóồổỗộốờởỡợớùủũụúừửữựứỳỷỹỵý";

/// The language of `text`, if it has words in one the translator knows.
pub fn detect(text: &str) -> Option<TransLang> {
    let (mut hangul, mut han, mut kana, mut latin, mut marked) = (0, 0, 0, 0, 0);
    // Links are not words.
    for word in text.split_whitespace().filter(|w| !w.contains("://")) {
        for c in word.chars().flat_map(char::to_lowercase) {
            match c {
                '\u{ac00}'..='\u{d7a3}' | '\u{1100}'..='\u{11ff}' => hangul += 1,
                '\u{3040}'..='\u{30ff}' => kana += 1,
                '\u{4e00}'..='\u{9fff}' => han += 1,
                'a'..='z' => latin += 1,
                c if VIETNAMESE.contains(c) => marked += 1,
                _ => {}
            }
        }
    }
    if kana > 0 {
        None
    } else if hangul > 0 && hangul >= han {
        Some(TransLang::Ko)
    } else if han > 0 {
        Some(TransLang::ZhHans)
    } else if marked > 0 {
        Some(TransLang::Vi)
    } else {
        (latin > 1).then_some(TransLang::En)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum TranslationStatus {
    Translating,
    Done(String),
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum TranslationStatus {
        Translating,
        Done,
        Failed,
    }
);

/// The translation on screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Translation {
    pub req: u64,
    pub conv: ConvId,
    pub original: String,
    pub source: TransLang,
    pub target: TransLang,
    pub status: TranslationStatus,
}

zalo_redact::redacted_debug!(struct Translation { req, conv });

#[derive(Clone, PartialEq, Eq)]
pub struct TranslateCommand {
    pub req: u64,
    pub conv: ConvId,
    pub text: String,
    pub source: TransLang,
    pub target: TransLang,
}

zalo_redact::redacted_debug!(struct TranslateCommand { req, conv });

#[derive(Clone, PartialEq, Eq)]
pub struct TranslateEvent {
    pub req: u64,
    pub result: Result<String, String>,
}

zalo_redact::redacted_debug!(struct TranslateEvent { req });

#[derive(Clone, Debug, Default)]
pub struct Translator {
    current: Option<Translation>,
    next: u64,
}

impl Translator {
    pub fn current(&self) -> Option<&Translation> {
        self.current.as_ref()
    }

    /// Starts translating `text`; `None` if it has no translatable language or the target does
    /// not go with it.
    pub fn start(
        &mut self,
        conv: &ConvId,
        text: &str,
        target: Option<TransLang>,
    ) -> Option<TranslateCommand> {
        let source = detect(text)?;
        let targets = TransLang::targets(source);
        let target = target.unwrap_or(targets[0]);
        if !targets.contains(&target) {
            return None;
        }
        self.next += 1;
        let command = TranslateCommand {
            req: self.next,
            conv: conv.clone(),
            text: text.to_owned(),
            source,
            target,
        };
        self.current = Some(Translation {
            req: command.req,
            conv: command.conv.clone(),
            original: command.text.clone(),
            source,
            target,
            status: TranslationStatus::Translating,
        });
        Some(command)
    }

    pub fn close(&mut self) {
        self.current = None;
    }

    /// An answer for a translation that is no longer shown is dropped.
    pub fn apply(&mut self, event: TranslateEvent) {
        if let Some(t) = self.current.as_mut().filter(|t| t.req == event.req) {
            t.status = match event.result {
                Ok(text) => TranslationStatus::Done(text),
                Err(reason) => TranslationStatus::Failed(reason),
            };
        }
    }

    pub fn clear(&mut self) {
        self.current = None;
    }
}

/// Where the conversion of one voice message is.
#[derive(Clone, PartialEq, Eq)]
pub enum VoiceText {
    Pending,
    Done {
        text: String,
        /// The server cut a long message's text short.
        truncated: bool,
    },
    /// `retry`: asking again may work.
    Failed {
        retry: bool,
    },
}

zalo_redact::redacted_debug!(
    enum VoiceText {
        Pending,
        Done,
        Failed,
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_script() {
        assert_eq!(detect("hello there"), Some(TransLang::En));
        assert_eq!(detect("Chào bạn"), Some(TransLang::Vi));
        assert_eq!(detect("你好"), Some(TransLang::ZhHans));
        assert_eq!(detect("안녕하세요"), Some(TransLang::Ko));
        assert_eq!(detect("こんにちは"), None);
        assert_eq!(detect("123 :) https://example.com/path"), None);
        assert_eq!(detect("k"), None);
    }

    #[test]
    fn only_the_latest_request_is_answered() {
        let mut t = Translator::default();
        let conv = ConvId::new("u:1");
        assert!(t.start(&conv, "hi all", Some(TransLang::Ko)).is_none());
        let first = t.start(&conv, "Chào bạn", None).unwrap();
        assert_eq!(first.target, TransLang::En);
        let second = t.start(&conv, "Chào bạn", Some(TransLang::Ko)).unwrap();
        t.apply(TranslateEvent {
            req: first.req,
            result: Ok("old".into()),
        });
        assert_eq!(t.current().unwrap().status, TranslationStatus::Translating);
        t.apply(TranslateEvent {
            req: second.req,
            result: Err("offline".into()),
        });
        assert_eq!(
            t.current().unwrap().status,
            TranslationStatus::Failed("offline".into())
        );
    }
}
