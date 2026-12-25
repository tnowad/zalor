//! The file quick messages are exported to and imported from.

use serde::{Deserialize, Serialize};
use zalor_model::writing::{LocalQuick, MAX_LOCAL_QUICK};

/// Longest file read.
pub(crate) const MAX_FILE: usize = 4 << 20;

#[derive(Serialize, Deserialize)]
struct File {
    zalor_quick_messages: u32,
    items: Vec<LocalQuick>,
}

pub(crate) fn export(items: &[LocalQuick]) -> String {
    let file = File {
        zalor_quick_messages: 1,
        items: items.to_vec(),
    };
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// The messages in `text`; `None` when it is not such a file.
pub(crate) fn import(text: &str) -> Option<Vec<LocalQuick>> {
    if text.len() > MAX_FILE {
        return None;
    }
    let file: File = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    (file.zalor_quick_messages == 1 && file.items.len() <= MAX_LOCAL_QUICK).then_some(file.items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_exported_is_imported_and_other_text_is_not() {
        let items = vec![LocalQuick {
            id: 1,
            folder: "Việc".into(),
            keyword: "chao".into(),
            text: "Chào {name}".into(),
        }];
        assert_eq!(import(&export(&items)).map(|i| i == items), Some(true));
        assert!(import("{}").is_none());
        assert!(import("hello").is_none());
    }
}
