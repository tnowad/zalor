//! `{date}`, `{time}` and `{clipboard}` in quick messages, besides `{name}` and `{me}`.

use chrono::{DateTime, Local, TimeZone};

/// Fills the date and time of `now_ms` in.
pub(crate) fn fill_time(text: &str, now_ms: i64) -> String {
    let Some(now): Option<DateTime<Local>> = Local.timestamp_millis_opt(now_ms).single() else {
        return text.to_owned();
    };
    text.replace("{date}", &now.format("%d/%m/%Y").to_string())
        .replace("{time}", &now.format("%H:%M").to_string())
}

/// Takes the first `{clipboard}` out: the text without it and the character it was at, where
/// the clipboard is to be pasted.
pub(crate) fn clipboard_at(text: &str) -> Option<(String, usize)> {
    let (before, after) = text.split_once("{clipboard}")?;
    let after = after.replace("{clipboard}", "");
    Some((format!("{before}{after}"), before.chars().count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_time_and_the_place_of_the_clipboard() {
        let filled = fill_time("{date} {time} {name}", 0);
        assert!(filled.ends_with("{name}") && !filled.contains("{date}"));
        assert_eq!(clipboard_at("à: {clipboard}."), Some(("à: .".into(), 3)));
        assert_eq!(clipboard_at("x"), None);
    }
}
