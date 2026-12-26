use super::*;

fn burst(uid: u64, icon: &str, source: BurstSource) -> ReactionBurst {
    ReactionBurst {
        conv: ConvId::new("a"),
        uid,
        icon: icon.into(),
        source,
        at: None,
    }
}

#[test]
fn a_mouse_keeps_the_latest_icon_of_each_message_and_a_finger_every_one() {
    let new = [
        burst(1, "a", BurstSource::Local),
        burst(1, "b", BurstSource::Other),
        burst(2, "c", BurstSource::OwnElsewhere),
    ];
    let conv = ConvId::new("a");
    let icons = |finger, quick| {
        take(new.iter(), &conv, finger, quick)
            .iter()
            .map(|p| (p.icon.clone(), p.quick))
            .collect::<Vec<_>>()
    };
    let own = |icon: &str, quick| (icon.to_owned(), quick);
    assert_eq!(icons(false, Some(1)), [own("b", false), own("c", false)]);
    assert_eq!(icons(true, Some(1)), [own("a", true), own("b", false)]);
    assert_eq!(icons(true, None), [own("a", false), own("b", false)]);
    assert!(take(new.iter(), &ConvId::new("z"), true, None).is_empty());
}
