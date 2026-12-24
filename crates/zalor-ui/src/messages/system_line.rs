//! The words of what the model and the cache keep as data or as English markers: system lines
//! ([`zalor_model::system_line`]), call lines, `[Image]` and the like. Everything that shows
//! such a string goes through here, so it follows the language the app is in now.

use std::borrow::Cow;

use zalor_model::{CallRecord, RECALLED_TEXT, VANISHED_TEXT, system_line as line};

use crate::i18n::{Lang, t, t_dyn, tf, with_lang};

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
    let fallback = with_lang(Lang::En, || by_key(key, args));
    line::encode(&fallback, key, args)
}

/// The server's sentence in both languages; plain text when there is nothing to translate.
pub fn bilingual(en: &str, vi: &str) -> String {
    let fallback = with_lang(Lang::En, || words(en));
    if en == vi && fallback == en {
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
    let mut text = t_dyn(key).to_owned();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), &words(value));
    }
    text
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

/// The English markers that stand for a whole preview.
fn whole(text: &str) -> Option<&'static str> {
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
        _ => return None,
    };
    Some(t(key))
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

/// A preview (a chat-list line, a notification, a row of a list of messages) as text.
pub fn localize(preview: &str) -> String {
    if line::decode(preview).is_some() {
        return resolve(preview).into_owned();
    }
    if let Some(record) = CallRecord::from_marker(preview) {
        return crate::call_text::describe(&record);
    }
    if let Some(text) = whole(preview) {
        return text.to_owned();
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
    fn markers_are_worded() {
        assert_eq!(both("[Image]"), ["[Photo]", "[Hình ảnh]"]);
        assert_eq!(both("[File] a.pdf")[1], "[File] a.pdf");
        assert_eq!(both("[Contact] An")[1], "[Danh thiếp] An");
        assert_eq!(both(RECALLED_TEXT)[1], "Tin nhắn đã được thu hồi");
        assert!(both("Unsupported message (type x)")[1].contains('x'));
        assert_eq!(both("[Linked] text")[1], "[Linked] text");
    }
}
