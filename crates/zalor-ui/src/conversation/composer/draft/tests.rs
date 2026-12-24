use super::*;

/// Types `s` at the end, one character at a time, as the widget would.
fn type_text(d: &mut Draft, s: &str) {
    for c in s.chars() {
        let old = d.text.clone();
        d.text.push(c);
        assert_eq!(d.sync(&old), SyncOutcome::Kept);
    }
}

#[test]
fn a_stored_draft_comes_back_with_styles_lists_and_mentions() {
    let mut d = Draft::default();
    type_text(&mut d, "Chào 😀 An\nhai");
    d.toggle(0..4, Toggle::Bold);
    d.set_color(5..6, Some(0x00db_342e));
    d.insert_mention(7..9, "An", "42", MentionKind::User);
    let last = d.text.chars().count();
    d.toggle_list(&(last..last), ListKind::Bullet);
    d.indent(&(last..last), 1);
    let rich = d.to_rich();
    assert!(
        !rich.mentions.is_empty() && rich.styles.len() >= 3,
        "{rich:?}"
    );
    let back = Draft::from_rich(&rich, None);
    assert_eq!(back.text, d.text);
    assert_eq!(back.to_rich(), rich);
    assert_eq!(back.styles(), d.styles());
    assert_eq!(back.line_styles(), d.line_styles());
    assert_eq!(back.mentions(), d.mentions());
    // Offsets past the text are dropped, not panicked on.
    let mut odd = rich.clone();
    odd.styles.push(TextStyle {
        start: 400,
        len: 9,
        kind: StyleKind::Bold,
    });
    assert_eq!(Draft::from_rich(&odd, None).to_rich(), rich);
}

#[test]
fn typed_text_takes_the_pending_style() {
    let mut d = Draft::default();
    type_text(&mut d, "Xin ");
    d.toggle(4..4, Toggle::Bold);
    type_text(&mut d, "chào");
    d.caret_moved();
    let r = d.to_rich();
    assert_eq!(r.text, "Xin chào");
    assert_eq!(
        r.styles,
        vec![TextStyle {
            start: 4,
            len: 4,
            kind: StyleKind::Bold
        }]
    );
}

#[test]
fn selection_toggles_and_runs_merge() {
    let mut d = Draft::default();
    type_text(&mut d, "một hai ba");
    d.toggle(0..7, Toggle::Bold);
    d.toggle(4..7, Toggle::Italic);
    d.set_color(4..10, Some(0x00db_342e));
    let r = d.to_rich();
    let got: Vec<(u32, u32, String)> = r
        .styles
        .iter()
        .map(|s| (s.start, s.len, s.kind.code()))
        .collect();
    assert_eq!(
        got,
        vec![
            (0, 4, "b".into()),
            (4, 3, "b".into()),
            (4, 3, "i".into()),
            (4, 3, "c_db342e".into()),
            (7, 3, "c_db342e".into()),
        ]
    );
    // Toggling a fully bold range turns it off.
    d.toggle(0..7, Toggle::Bold);
    assert!(!d.is_on(0..7, Toggle::Bold));
}

#[test]
fn mention_offsets_are_utf16_with_vietnamese_and_emoji() {
    let mut d = Draft::default();
    type_text(&mut d, "😀 Chào @ng");
    // "😀 Chào " is 7 chars; the '@' is at char 7.
    let caret = d.insert_mention(7..10, "Nguyễn Văn Ánh", "123", MentionKind::User);
    type_text(&mut d, "ơi 👋");
    let r = d.to_rich();
    assert_eq!(r.text, "😀 Chào @Nguyễn Văn Ánh ơi 👋");
    assert_eq!(caret, 7 + 15 + 1);
    // The emoji is 2 UTF-16 units, so the '@' is at unit 8 although it is char 7.
    assert_eq!(
        r.mentions,
        vec![Mention {
            uid: "123".into(),
            pos: 8,
            len: 15,
            kind: MentionKind::User
        }]
    );
    let at = r.text.find('@').unwrap();
    let end = at + "@Nguyễn Văn Ánh".len();
    assert_eq!(zalor_model::compose::byte_to_utf16(&r.text, at), 8);
    assert_eq!(zalor_model::compose::byte_to_utf16(&r.text, end), 23);
}

#[test]
fn decomposed_vietnamese_counts_each_mark() {
    let mut d = Draft::default();
    // "Việt" with e + combining circumflex + combining dot below: 6 chars, 6 units.
    type_text(&mut d, "Vie\u{0302}\u{0323}t ");
    d.insert_mention(6..6, "All", "-1", MentionKind::All);
    let r = d.to_rich();
    assert_eq!(r.mentions[0].pos, 6);
    assert_eq!(r.mentions[0].len, 4);
    assert_eq!(r.mentions[0].kind, MentionKind::All);
}

#[test]
fn backspace_into_a_mention_removes_it_whole() {
    let mut d = Draft::default();
    type_text(&mut d, "hi @a");
    d.insert_mention(3..5, "An", "1", MentionKind::User);
    assert_eq!(d.text, "hi @An ");
    // Backspace twice: the space, then the 'n' of the mention.
    let old = d.text.clone();
    d.text.pop();
    assert_eq!(d.sync(&old), SyncOutcome::Kept);
    let old = d.text.clone();
    d.text.pop();
    assert_eq!(d.sync(&old), SyncOutcome::Rewritten { cursor: 3 });
    assert_eq!(d.text, "hi ");
    assert!(d.mentions().is_empty());
}

#[test]
fn typing_inside_a_mention_unmakes_it_and_edits_before_shift_it() {
    let mut d = Draft::default();
    type_text(&mut d, "@");
    d.insert_mention(0..1, "An", "1", MentionKind::User);
    let old = d.text.clone();
    d.text.insert(0, 'X');
    d.sync(&old);
    assert_eq!(d.mentions()[0].range, 1..4);
    let old = d.text.clone();
    d.text.insert(2, 'y'); // between '@' and 'A'
    d.sync(&old);
    assert!(d.mentions().is_empty());
}

#[test]
fn ime_composition_replaces_preedit_cleanly() {
    // An IME first inserts the preedit "a", then replaces it with "â", then commits "ấ".
    let mut d = Draft::default();
    type_text(&mut d, "B");
    d.toggle(1..1, Toggle::Underline);
    for step in ["Ba", "Bâ", "Bấ"] {
        let old = d.text.clone();
        d.text = step.to_owned();
        assert_eq!(d.sync(&old), SyncOutcome::Kept);
    }
    assert_eq!(d.styles().len(), 2);
    assert!(d.styles()[1].underline);
    assert!(!d.styles()[0].underline);
}

#[test]
fn lists_indent_and_newlines() {
    let mut d = Draft::default();
    type_text(&mut d, "một");
    d.toggle_list(&(0..0), ListKind::Bullet);
    type_text(&mut d, "\nhai");
    assert_eq!(d.line_styles()[1].list, Some(ListKind::Bullet));
    d.indent(&(4..4), 1);
    let r = d.to_rich();
    let got: Vec<(u32, u32, String)> = r
        .styles
        .iter()
        .map(|s| (s.start, s.len, s.kind.code()))
        .collect();
    assert_eq!(
        got,
        vec![
            (0, 3, "lst_1".into()),
            (4, 3, "lst_1".into()),
            (4, 3, "ind_10".into()),
        ]
    );
    // Joining the lines keeps the first line's style.
    let old = d.text.clone();
    d.text = "mộthai".into();
    d.sync(&old);
    assert_eq!(d.line_styles().len(), 1);
}

#[test]
fn undo_and_redo_restore_styles() {
    let mut d = Draft::default();
    type_text(&mut d, "abc def");
    d.toggle(0..3, Toggle::Bold);
    assert!(!d.to_rich().styles.is_empty());
    assert!(d.undo());
    assert!(d.to_rich().styles.is_empty());
    assert!(d.redo());
    assert!(!d.to_rich().styles.is_empty());
    while d.undo() {}
    assert_eq!(d.text, "");
}

#[test]
fn size_default_is_not_sent() {
    let mut d = Draft::default();
    type_text(&mut d, "ab");
    d.set_size(0..1, SIZE_LARGE);
    d.set_size(1..2, SIZE_DEFAULT);
    let r = d.to_rich();
    assert_eq!(r.styles.len(), 1);
    assert_eq!(r.styles[0].kind, StyleKind::Size(18));
    d.clear_format(0..2);
    assert!(d.to_rich().styles.is_empty());
}
