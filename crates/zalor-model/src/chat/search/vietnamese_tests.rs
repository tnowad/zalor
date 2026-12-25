use super::*;
use crate::search_filter::{Filter, is_kind};
use crate::search_syntax::Kind;

fn score(query: &str, text: &str) -> Option<u32> {
    Query::new(query).unwrap().score(text)
}

#[test]
fn without_marks_finds_with_marks_and_exact_marks_rank_first() {
    let exact = score("bán", "Bán nhà").unwrap();
    let other = score("bán", "Bạn nhà").unwrap();
    assert!(exact > other);
    assert_eq!(score("ban", "Bán nhà"), score("ban", "Bạn nhà"));
    // Both Unicode forms, on either side.
    assert_eq!(score("bán", "Ba\u{301}n nhà"), Some(exact));
    assert_eq!(score("ba\u{301}n", "Bán nhà"), Some(exact));
}

#[test]
fn d_and_dd() {
    assert!(score("da nang", "Đà Nẵng").is_some());
    assert!(score("đà", "Đà Nẵng").unwrap() > score("đà", "da thịt").unwrap());
}

#[test]
fn telex_and_vni_left_behind_and_compounds() {
    assert!(score("tieesng vieetj", "Tiếng Việt").is_some());
    assert!(score("vie65t", "Việt Nam").is_some());
    assert!(score("hanoi", "Đi Hà Nội").is_some());
    assert!(score("meetings", "the meeting is on").is_some());
    // As written beats another reading.
    assert!(score("di hoc", "đi học").unwrap() > score("dihoc", "đi học").unwrap());
    let q = Query::new("hanoi").unwrap();
    let text = "Đi Hà Nội nhé";
    assert_eq!(&text[q.ranges(text)[0].clone()], "Hà Nội");
    assert_eq!(&text[find_matches(text, "noij")[0].clone()], "Nội");
}

#[test]
fn filters_alone_and_kinds() {
    assert_eq!(Query::everything().score("x"), Some(10));
    let link = MessageBody::Text("xem https://a.vn/x".into());
    assert!(is_kind(&link, Kind::Link));
    assert!(!is_kind(
        &MessageBody::Text("http:// thôi".into()),
        Kind::Link
    ));
    let only = Filter {
        convs: Some(vec![(ConvId::new("a"), Timestamp(10))]),
        exclude: vec![ConvId::new("b")],
        ..Filter::default()
    };
    let who = UserId::new("u");
    assert!(only.allows_message(&ConvId::new("a"), &who, Timestamp(10), &link));
    assert!(!only.allows_message(&ConvId::new("a"), &who, Timestamp(9), &link));
    assert!(!only.allows_message(&ConvId::new("b"), &who, Timestamp(99), &link));
}

#[test]
fn a_further_page_lists_more_of_the_same_matches() {
    let mut filter = Filter::default();
    assert_eq!(filter.pages(), 1);
    filter.more = u16::MAX;
    assert_eq!(
        filter.pages(),
        usize::from(crate::search_filter::MAX_MORE_PAGES) + 1
    );
    assert!(!filter.is_active());
}
