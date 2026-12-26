use super::SurfaceId;
use crate::{Account, ClientEvent, ConvId, Conversation, ConversationKind, State, UserId};

fn state() -> State {
    let mut s = State::default();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(
        ["a", "b"]
            .map(|id| {
                let kind = ConversationKind::Direct {
                    peer: UserId::new(id),
                };
                Conversation::new(ConvId::new(id), kind, id.to_owned())
            })
            .into(),
    ));
    s
}

#[test]
fn what_one_surface_says_leaves_the_others_as_they_are() {
    let mut s = state();
    let (a, b) = (ConvId::new("a"), ConvId::new("b"));
    s.set_watched(SurfaceId(1), Some(a.clone()));
    s.set_watched(SurfaceId(2), Some(b.clone()));
    s.set_shown_apart(SurfaceId(1), vec![a.clone()]);
    s.set_watched(SurfaceId::POPOUTS, None);
    s.set_shown_apart(SurfaceId::POPOUTS, Vec::new());
    assert!(s.reading(&a) && s.reading(&b));
    assert_eq!(s.surfaces.shown().collect::<Vec<_>>(), [&a]);
    s.set_watched(SurfaceId(2), None);
    assert!(s.reading(&a) && !s.reading(&b));
}
