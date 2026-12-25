use super::*;
use crate::{Attachment, MessageBody};

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn photo(url: &str) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind: AttachmentKind::Image {
            width: 1,
            height: 1,
        },
        name: String::new(),
        size: 5,
        url: Some(url.to_owned()),
        thumb_url: None,
        full_url: None,
        duration_ms: 0,
        album: None,
        folder: false,
        urgency: None,
    })
}

fn put(g: &mut Gallery, c: &str, id: &str, ts: i64, body: &MessageBody) {
    let (c, id) = (conv(c), MsgId::new(id));
    let items = items_of(&c, &id, &UserId::new("1"), Timestamp(ts), body, 0);
    g.put(&c, &id, items);
}

fn ids(g: &Gallery) -> Vec<String> {
    g.iter().map(|i| i.msg.as_str().to_owned()).collect()
}

#[test]
fn a_message_gives_its_attachment_or_its_links() {
    let body = MessageBody::Text("xem https://a.vn/x, www.b.vn và https://a.vn/x".into());
    let items = items_of(
        &conv("u:1"),
        &MsgId::new("9"),
        &UserId::new("1"),
        Timestamp(1),
        &body,
        0,
    );
    let urls: Vec<_> = items.iter().map(|i| (i.part, i.url.as_str())).collect();
    assert_eq!(urls, [(0, "https://a.vn/x"), (1, "https://www.b.vn")]);
    let mut g = Gallery::default();
    put(&mut g, "u:1", "1", 1, &MessageBody::Recalled);
    put(&mut g, "u:1", "2", 2, &MessageBody::Text("hi".into()));
    assert!(g.is_empty());
}

#[test]
fn newest_first_and_a_removed_message_never_comes_back() {
    let mut g = Gallery::default();
    put(&mut g, "u:1", "1", 10, &photo("https://a/1"));
    put(&mut g, "u:2", "2", 30, &photo("https://a/2"));
    put(&mut g, "u:1", "3", 20, &photo("https://a/3"));
    assert_eq!(ids(&g), ["2", "3", "1"]);
    let before = g.revision();
    put(&mut g, "u:1", "3", 20, &photo("https://a/3"));
    assert_eq!(g.revision(), before, "unchanged is no change");
    g.remove(&conv("u:2"), &MsgId::new("2"));
    // A read of the history that was made before the recall.
    let late = items_of(
        &conv("u:2"),
        &MsgId::new("2"),
        &UserId::new("1"),
        Timestamp(30),
        &photo("https://a/2"),
        0,
    );
    g.take_loaded(GalleryIndex::from_items(late), false);
    assert_eq!(ids(&g), ["3", "1"]);
    g.drop_chat(&conv("u:1"), Timestamp(10));
    assert_eq!(ids(&g), ["3"]);
    put(&mut g, "u:1", "0", 5, &photo("https://a/0"));
    assert_eq!(ids(&g), ["3"]);
}

#[test]
fn the_index_keeps_the_newest_only() {
    let mut g = Gallery::default();
    for n in 0..MAX_ITEMS + 3 {
        let ts = i64::try_from(n).unwrap();
        put(&mut g, "u:1", &n.to_string(), ts, &photo("https://a/p"));
    }
    assert_eq!(g.len(), MAX_ITEMS);
    assert!(g.truncated());
    assert_eq!(g.iter().last().unwrap().ts, Timestamp(3));
}
