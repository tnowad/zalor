use super::*;
use zalor_model::Live;

fn place(lat: &str, lng: &str) -> Location {
    Location {
        lat: lat.into(),
        lng: lng.into(),
        label: "Ho Guom".into(),
        address: "Hoan Kiem, Ha Noi".into(),
        ..Location::default()
    }
}

#[test]
fn a_card_says_the_address_and_the_numbers_and_offers_the_place() {
    let (body, footer) = card_text(&place("21.028511", "105.852"), "Lan");
    assert_eq!(body, "Hoan Kiem, Ha Noi\n21.028511, 105.852");
    assert_eq!(footer, t("place.view"));
    let (body, footer) = card_text(&place("NaN", "105"), "Lan");
    assert!(body.ends_with(t("place.unreadable")));
    assert_eq!(footer, "");
}

#[test]
fn a_live_card_says_who_and_whether_it_ended() {
    let mut live = place("21", "105");
    live.live = Some(Live::default());
    assert_eq!(title(&live), t("place.live"));
    let (body, _) = card_text(&live, "Lan");
    assert!(body.contains("Lan") && body.contains(t("place.follow")));
    live.live = Some(Live {
        ended_at: Some(Timestamp(1_000)),
        update_of: None,
    });
    let (body, _) = card_text(&live, "Lan");
    assert!(!body.contains(t("place.follow")));
    assert!(body.contains(&tf("place.last", &[("at", "21, 105")])));
}

#[test]
fn map_targets_are_built_from_the_numbers_only_and_may_be_opened() {
    let at = place("21.5", "-105.25");
    for android in [false, true] {
        let (targets, _) = map_targets(&at, android);
        assert_eq!(targets.len(), if android { 1 } else { 2 });
        for (_, url) in targets {
            assert!(url.contains("21.5"), "{url}");
            assert!(!url.contains("Guom"), "{url}");
            assert!(crate::card_actions::may_open(&url), "{url}");
        }
        assert!(map_targets(&place("91", "0"), android).0.is_empty());
    }
    for url in ["geo:0,0?q=intent://x", "file:///etc/passwd", "intent://x"] {
        assert!(!crate::card_actions::may_open(url), "{url}");
    }
}
