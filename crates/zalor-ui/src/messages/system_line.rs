//! The words of what the model and the cache keep as data or as English markers: system lines
//! ([`zalor_model::system_line`]), call lines, `[Image]` and the like. Everything that shows
//! such a string goes through here, so it follows the language the app is in now.

use std::borrow::Cow;

use zalor_model::e2ee::{GROUP_UNREADABLE_TEXT, UNREADABLE_TEXT};
use zalor_model::group_tools::{
    DraftError, POLL_MAX_OPTION, POLL_MAX_OPTIONS, POLL_MAX_QUESTION, POLL_MIN_OPTIONS,
    TOPIC_MAX_TEXT,
};
use zalor_model::{
    CallOutcome, CallRecord, MessageBody, RECALLED_TEXT, VANISHED_TEXT, system_line as line,
};

use crate::i18n::{Lang, fill, t, t_dyn, tf, with_lang};

/// Keys a phrase translator is asked for that are single words inside another line.
const WORDS: [&str; 5] = [
    "event.you",
    "event.you_lower",
    "event.someone",
    "gadmin.you",
    "gadmin.someone",
];

/// The line for the phrase `key` with its `{slots}`, to be kept as data. It has the shape of
/// [`tf`], so it takes its place wherever a line is made. A single word ("You") stays a token.
pub fn phrase(key: &str, args: &[(&str, &str)]) -> String {
    if WORDS.contains(&key) {
        return line::token(key);
    }
    let sealed: Vec<(&str, String)> = args.iter().map(|(n, v)| (*n, line::seal(v))).collect();
    let sealed: Vec<(&str, &str)> = sealed.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let fallback = with_lang(Lang::En, || by_key(key, &sealed));
    line::encode(&fallback, key, args)
}

/// The server's sentence in both languages; plain text when there is nothing to translate.
pub fn bilingual(en: &str, vi: &str) -> String {
    let sealed = line::seal(en);
    let fallback = with_lang(Lang::En, || words(&sealed));
    if en == vi && fallback == sealed {
        fallback
    } else {
        line::encode(&fallback, "", &[("en", en), ("vi", vi)])
    }
}

/// `text` with the words its tokens stand for.
fn words(text: &str) -> String {
    line::expand(text, |name| {
        match name.strip_prefix("dur:").and_then(|ms| ms.parse().ok()) {
            Some(ms) => crate::vanish_ui::duration_text(ms),
            None => t_dyn(name).to_owned(),
        }
    })
}

fn by_key(key: &str, args: &[(&str, &str)]) -> String {
    // "You was added": the reader alone takes the plural sentence.
    let you = line::seal(&line::token("event.you"));
    let key = if key == "event.added_one" && args.contains(&("members", you.as_str())) {
        "event.added_many"
    } else {
        key
    };
    let values: Vec<(&str, String)> = args.iter().map(|(n, v)| (*n, words(v))).collect();
    let values: Vec<(&str, &str)> = values.iter().map(|(n, v)| (*n, v.as_str())).collect();
    fill(t_dyn(key), &values)
}

/// A system line as text; any other string unchanged.
pub fn resolve(text: &str) -> Cow<'_, str> {
    let Some(kept) = line::decode(text) else {
        return Cow::Borrowed(text);
    };
    if kept.key.is_empty() {
        let code = crate::i18n::language().code();
        let sentence = [code, "en", "vi"].iter().find_map(|want| {
            kept.args
                .iter()
                .find(|(lang, s)| lang == want && !s.is_empty())
        });
        return Cow::Owned(sentence.map_or_else(|| kept.fallback.to_owned(), |(_, s)| words(s)));
    }
    let text = by_key(kept.key, &kept.args);
    // A key from a newer version: its English is better than its name.
    if text == kept.key {
        Cow::Borrowed(kept.fallback)
    } else {
        Cow::Owned(text)
    }
}

/// What is wrong with a poll, note or reminder being written.
pub(crate) fn draft_error(error: &DraftError) -> String {
    let limit = |key, n: usize| tf(key, &[("n", &n.to_string())]);
    match error {
        DraftError::EmptyQuestion => t("draft.empty_question").to_owned(),
        DraftError::QuestionTooLong => limit("draft.question_long", POLL_MAX_QUESTION),
        DraftError::TooFewOptions => limit("draft.few_options", POLL_MIN_OPTIONS),
        DraftError::TooManyOptions => limit("draft.many_options", POLL_MAX_OPTIONS),
        DraftError::OptionTooLong => limit("draft.option_long", POLL_MAX_OPTION),
        DraftError::DuplicateOption(o) => tf("draft.duplicate", &[("o", o)]),
        DraftError::PastTime => t("draft.past").to_owned(),
        DraftError::EmptyText => t("draft.empty").to_owned(),
        DraftError::TextTooLong => limit("draft.long", TOPIC_MAX_TEXT),
    }
}

/// The English markers a message's preview may be as a whole.
fn marker(text: &str) -> Option<&'static str> {
    let key = match text {
        "[Image]" => "preview.photo_tag",
        "[Video]" => "preview.video_tag",
        "[GIF]" => "preview.gif_tag",
        "[Sticker]" => "preview.sticker_tag",
        "[Voice]" | "[Voice message]" => "preview.voice_tag",
        "[Video message]" => "preview.video_message_tag",
        "[Live video]" => "preview.live_video_tag",
        "[Live location]" => "preview.live_location_tag",
        "[Drawing]" => "preview.drawing_tag",
        "[Message]" => "preview.message_tag",
        "The chat theme was changed" => "preview.theme_changed",
        "Missed call" => "callline.missed",
        "Outgoing call · no answer" => "preview.call_no_answer",
        "Outgoing call" => "callline.outgoing",
        "Incoming call" => "callline.incoming",
        RECALLED_TEXT => "preview.recalled",
        VANISHED_TEXT => "vanish.deleted",
        UNREADABLE_TEXT => "fixed.unreadable",
        GROUP_UNREADABLE_TEXT => "fixed.unreadable_group",
        _ => return None,
    };
    Some(t(key))
}

/// A sentence the app (the model, the backend) keeps in English, in the app's language; any
/// other string unchanged. Not for what people write: see [`localize`] and [`body_line`].
pub fn sentence(text: &str) -> String {
    let key = match text {
        "Earlier messages of this chat are only on your phone. Use “Sync messages from phone” to copy them here. New messages appear as they arrive." => {
            "fixed.history_one_to_one"
        }
        "Zalo's server does not return this group's earlier messages to this account. New messages appear here as they arrive." => {
            "fixed.history_hidden"
        }
        "Zalo's server returned no earlier messages for this group. New messages appear here as they arrive." => {
            "fixed.history_empty"
        }
        "another Zalo Web/PC session took over" => "fixed.taken_over",
        "The group name has characters that are not allowed." => "fixed.group_name_chars",
        "The group name is too long (50 characters at most)." => "fixed.group_name_long",
        "Pick at least 2 people: a group has 3 or more members." => "fixed.group_few_members",
        "Reply later" => "fixed.reply_later",
        "the file is no longer on Zalo's server" => "err.file_gone",
        "the video is no longer on Zalo's server" => "err.video_gone",
        "Enter a valid phone number." => "err.phone_invalid",
        // Device names that are also what the settings store.
        "Front camera" => "calls.camera_front",
        "Back camera" => "calls.camera_back",
        _ => return text.to_owned(),
    };
    t(key).to_owned()
}

/// A banner or a notice of the app: a kept line, or a [`sentence`].
pub fn message(text: &str) -> String {
    if line::decode(text).is_some() {
        resolve(text).into_owned()
    } else {
        sentence(text)
    }
}

/// The one line that stands for `body`. What a person typed is left as they typed it, even when
/// it reads like one of the app's markers.
pub fn body_line(body: &MessageBody) -> String {
    let line = body.preview_text();
    match body {
        MessageBody::Text(text) if text != UNREADABLE_TEXT && text != GROUP_UNREADABLE_TEXT => line,
        MessageBody::RichText(r) => match r.urgency.map(zalor_model::urgency::Urgency::tag) {
            Some(tag) => match line.strip_prefix(tag) {
                Some(rest) => format!("{}{rest}", localize(tag)),
                None => line,
            },
            None => line,
        },
        _ => localize(&line),
    }
}

/// The English markers that lead a preview, before a name or a title.
const LEADING: [(&str, &str); 12] = [
    ("[File]", "preview.file_tag"),
    ("[Folder]", "preview.folder_tag"),
    ("[Link]", "preview.link_tag"),
    ("[Location]", "preview.location_tag"),
    ("[Contact]", "preview.contact_tag"),
    ("[Poll]", "preview.poll_tag"),
    ("[To-do]", "preview.todo_tag"),
    ("[Task]", "preview.todo_tag"),
    ("[Card]", "preview.card_tag"),
    ("[Bank account]", "preview.bank_tag"),
    ("[Urgent]", "preview.urgent_tag"),
    ("[Important]", "preview.important_tag"),
];

/// The call behind an English call line: a chat-list row from the server, or one cached
/// before calls were markers.
fn english_call(text: &str) -> Option<CallRecord> {
    let duration_s = text.rsplit_once(" · ").and_then(|(_, time)| {
        time.split(':').try_fold(0u32, |sum, part| {
            Some(sum.checked_mul(60)? + part.parse::<u32>().ok()?)
        })
    });
    let mut outcomes = vec![
        CallOutcome::Missed,
        CallOutcome::Declined,
        CallOutcome::PeerDeclined,
        CallOutcome::NoAnswer,
        CallOutcome::Cancelled,
        CallOutcome::Busy,
    ];
    if duration_s.is_some() {
        outcomes.push(CallOutcome::Completed);
    }
    let sides = [(true, false), (false, false), (true, true), (false, true)];
    outcomes.into_iter().find_map(|outcome| {
        sides.into_iter().find_map(|(outgoing, video)| {
            let record = CallRecord {
                outgoing,
                video,
                outcome: outcome.clone(),
                duration_s: duration_s.unwrap_or(0),
            };
            (record.describe() == text).then_some(record)
        })
    })
}

/// A preview (a chat-list line, a notification, a row of a list of messages) as text.
pub fn localize(preview: &str) -> String {
    if line::decode(preview).is_some() {
        return resolve(preview).into_owned();
    }
    if let Some(record) = CallRecord::from_marker(preview) {
        return crate::call_text::describe(&record);
    }
    if let Some(text) = marker(preview) {
        return text.to_owned();
    }
    if let Some(record) = english_call(preview) {
        return crate::call_text::describe(&record);
    }
    for (marker, key) in LEADING {
        if let Some(rest) = preview.strip_prefix(marker)
            && (rest.is_empty() || rest.starts_with(' '))
        {
            return format!("{}{rest}", t(key));
        }
    }
    if let Some(kind) = preview
        .strip_prefix("Unsupported message (type ")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return tf("preview.unsupported", &[("type", kind)]);
    }
    preview.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(text: &str) -> [String; 2] {
        Lang::ALL.map(|lang| with_lang(lang, || localize(text)))
    }

    #[test]
    fn a_kept_line_follows_the_language() {
        let you = phrase("event.you", &[]);
        let kept = phrase("event.left", &[("members", &you)]);
        assert_eq!(both(&kept), ["You left the group", "Bạn đã rời nhóm"]);
        assert_eq!(kept.lines().next(), Some("You left the group"));
    }

    #[test]
    fn server_sentences_follow_the_language() {
        let you = line::token("chats.you");
        let kept = bilingual(&format!("{you} voted"), &format!("{you} đã bình chọn"));
        assert_eq!(both(&kept), ["You voted", "Bạn đã bình chọn"]);
        assert_eq!(bilingual("same", "same"), "same");
    }

    #[test]
    fn a_duration_follows_the_language() {
        let who = line::token("chats.you");
        let time = line::token("dur:86400000");
        let kept = phrase("vanish.line_set", &[("who", &who), ("t", &time)]);
        assert_eq!(
            both(&kept),
            [
                "You set the disappearing time for messages to 1 day.",
                "Bạn đã đặt thời gian tự xóa cho tin nhắn là 1 ngày."
            ]
        );
    }

    #[test]
    fn old_and_unknown_lines_are_readable() {
        assert_eq!(both("An joined the group")[1], "An joined the group");
        let newer = line::encode("Something new", "event.not_yet", &[]);
        assert_eq!(both(&newer), ["Something new", "Something new"]);
    }

    #[test]
    fn sentences_kept_in_english_are_worded() {
        use zalor_model::NewGroup;
        let few = NewGroup::default().problem().unwrap();
        for text in [UNREADABLE_TEXT, GROUP_UNREADABLE_TEXT] {
            let [en, vi] = both(text);
            assert_eq!(en, text);
            assert_ne!(vi, text);
        }
        for text in [few, "Reply later"] {
            let [en, vi] = Lang::ALL.map(|lang| with_lang(lang, || message(text)));
            assert_eq!(en, text);
            assert_ne!(vi, text);
            // A chat partner writing the same words is not translated.
            assert_eq!(both(text), [text, text]);
        }
        with_lang(Lang::Vi, || {
            let text = draft_error(&DraftError::TooFewOptions);
            assert_eq!(text, "Thêm ít nhất 2 phương án.");
        });
    }

    #[test]
    fn hostile_names_stay_names() {
        let name =
            "{actor}\n\u{1e}event.left\u{1d}members\u{1d}x\u{1f}chats.you\u{1f}\u{1f}dur:1\u{1f}";
        let shown = line::plain(name);
        let actor = phrase("event.you", &[]);
        let kept = phrase("event.renamed", &[("actor", &actor), ("group", name)]);
        assert_eq!(
            with_lang(Lang::En, || resolve(&kept).into_owned()),
            format!("You renamed the group to \u{201c}{shown}\u{201d}")
        );
        let kept = phrase("event.removed", &[("actor", name), ("members", "Lan")]);
        assert_eq!(
            with_lang(Lang::En, || resolve(&kept).into_owned()),
            format!("{shown} removed Lan from the group")
        );
        // A server sentence carrying the name, the same in both languages or not.
        for kept in [bilingual(name, name), bilingual(name, "khác")] {
            assert!(with_lang(Lang::En, || localize(&kept)) == shown, "{kept:?}");
        }
    }

    #[test]
    fn typed_text_is_not_taken_for_a_marker() {
        with_lang(Lang::Vi, || {
            for text in ["Missed call", "[Image]", "Message recalled", "Front camera"] {
                assert_eq!(body_line(&MessageBody::Text(text.into())), text);
            }
            assert_eq!(body_line(&MessageBody::Recalled), t("preview.recalled"));
        });
    }

    #[test]
    fn markers_are_worded() {
        assert_eq!(both("[Image]"), ["[Photo]", "[Hình ảnh]"]);
        assert_eq!(both("[File] a.pdf")[1], "[File] a.pdf");
        assert_eq!(both("[Contact] An")[1], "[Danh thiếp] An");
        assert_eq!(both(RECALLED_TEXT)[1], "Tin nhắn đã được thu hồi");
        assert!(both("Unsupported message (type x)")[1].contains('x'));
        assert_eq!(both("[Linked] text")[1], "[Linked] text");
    }

    #[test]
    fn english_call_lines_follow_the_language() {
        with_lang(Lang::Vi, || {
            assert_eq!(localize("Missed video call"), t("callline.missed_video"));
            assert!(localize("Outgoing call · 1:05").ends_with("1:05"));
            assert_ne!(localize("Outgoing call · 1:05"), "Outgoing call · 1:05");
            assert_eq!(localize("Missed the call"), "Missed the call");
            assert_eq!(localize("Lunch · 12:30"), "Lunch · 12:30");
        });
    }

    #[test]
    fn the_reader_alone_was_not_added() {
        let you = line::token("event.you");
        let added = phrase("event.added_one", &[("members", &you), ("by", "Lan")]);
        assert_eq!(
            with_lang(Lang::En, || resolve(&added).into_owned()),
            "You were added to the group by Lan"
        );
    }
}
