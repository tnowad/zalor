use super::*;

const TODAY: Date = Date::new(2026, 12, 17);

fn edit(name: &str) -> ProfileEdit {
    ProfileEdit {
        name: name.into(),
        gender: Some(Gender::Female),
        birthday: Some(Date::new(1999, 2, 3)),
    }
}

#[test]
fn modes_map_to_the_wire_and_away_becomes_available() {
    assert_eq!(UserMode::Busy.wire(), 2);
    assert_eq!(UserMode::from_wire(2), UserMode::Busy);
    assert_eq!(UserMode::from_wire(9), UserMode::Available);
    assert_eq!(UserMode::Away.verified(), UserMode::Available);
    assert_eq!(UserMode::Busy.verified(), UserMode::Busy);
    assert!(UserMode::Busy.is_busy());
    assert!(!UserMode::Invisible.is_busy());
}

#[test]
fn the_name_is_required_after_cleaning() {
    assert_eq!(edit("").problem(TODAY), Some(EditProblem::NameMissing));
    assert_eq!(
        edit("  \u{3}\u{1} ").problem(TODAY),
        Some(EditProblem::NameMissing)
    );
    assert_eq!(edit(" Lan \u{2}Anh ").sent_name(), "Lan Anh");
    assert_eq!(edit("Lan").problem(TODAY), None);
}

#[test]
fn gender_and_birthday_are_checked() {
    let mut e = edit("Lan");
    e.gender = None;
    assert_eq!(e.problem(TODAY), Some(EditProblem::GenderMissing));
    let mut e = edit("Lan");
    e.birthday = Some(Date::new(2002, 2, 30));
    assert_eq!(e.problem(TODAY), Some(EditProblem::BirthdayInvalid));
    e.birthday = None;
    assert_eq!(e.problem(TODAY), Some(EditProblem::BirthdayInvalid));
}

#[test]
fn the_youngest_account_is_fourteen() {
    assert_eq!(max_birth_year(TODAY), 2012);
    assert!(birthday_valid(Date::new(2012, 12, 31), TODAY));
    assert!(!birthday_valid(Date::new(2013, 1, 1), TODAY));
    assert!(!birthday_valid(Date::new(1899, 12, 31), TODAY));
    assert!(birthday_valid(Date::new(2000, 2, 29), TODAY));
    assert!(!birthday_valid(Date::new(2001, 2, 29), TODAY));
    assert!(!birthday_valid(Date::new(2000, 13, 1), TODAY));
    assert!(!birthday_valid(Date::new(2000, 4, 31), TODAY));
}

#[test]
fn the_wire_forms_follow_the_bundle() {
    let e = edit("Lan");
    assert_eq!(e.gender_wire(), Some(1));
    assert_eq!(e.dob_wire().as_deref(), Some("1999-02-03"));
    let male = ProfileEdit {
        gender: Some(Gender::Male),
        ..e
    };
    assert_eq!(male.gender_wire(), Some(0));
}

#[test]
fn avatars_are_checked_size_first_then_pixels() {
    assert_eq!(
        check_avatar(6 * 1024, 1000, 1000),
        Some(AvatarProblem::TooSmallFile)
    );
    assert_eq!(check_avatar(7 * 1024, 1000, 1000), None);
    assert_eq!(
        check_avatar(30_000_000, 1000, 1000),
        Some(AvatarProblem::TooLargeFile)
    );
    assert_eq!(check_avatar(29_999_999, 1000, 1000), None);
    assert_eq!(
        check_avatar(50_000, 239, 500),
        Some(AvatarProblem::TooSmallPicture)
    );
    assert_eq!(
        check_avatar(50_000, 500, 239),
        Some(AvatarProblem::TooSmallPicture)
    );
    assert_eq!(check_avatar(50_000, 240, 240), None);
}

#[test]
fn crops_are_squares_inside_the_picture() {
    assert_eq!(
        Crop::centred(1000, 600),
        Crop {
            x: 200,
            y: 0,
            side: 600
        }
    );
    // Zoom 2 on the centre of a 1000x600 picture: a 300 px square in the middle.
    assert_eq!(
        Crop::zoomed(1000, 600, 2.0, 0.5, 0.5),
        Crop {
            x: 350,
            y: 150,
            side: 300
        }
    );
    // Pushed against the corners, the square stays inside.
    let c = Crop::zoomed(1000, 600, 2.0, 0.0, 1.0);
    assert_eq!((c.x, c.y, c.side), (0, 300, 300));
    let c = Crop::zoomed(1000, 600, 2.0, 1.0, 0.0);
    assert_eq!((c.x, c.y, c.side), (700, 0, 300));
    // Zoom below 1 is 1.
    assert_eq!(Crop::zoomed(800, 800, 0.2, 0.5, 0.5).side, 800);
}

#[test]
fn state_tracks_saving_failures_and_the_mode() {
    let mut s = MyProfileState::default();
    assert_eq!(s.mode(), UserMode::Available);
    s.begin();
    assert!(s.saving());
    s.apply(MyProfileEvent::Failed(EditFailure::Name));
    assert!(!s.saving());
    assert_eq!(s.failure(), Some(EditFailure::Name));
    s.begin();
    assert_eq!(s.failure(), None);
    s.apply(MyProfileEvent::Saved { avatar: false });
    assert_eq!((s.saved(), s.avatar_saved(), s.saving()), (1, 0, false));
    s.apply(MyProfileEvent::Saved { avatar: true });
    assert_eq!(s.avatar_saved(), 1);

    s.apply(MyProfileEvent::ModeSet(UserMode::Busy));
    assert!(s.mode().is_busy());
    s.show_mode(UserMode::Available);
    assert!(!s.mode().is_busy(), "shown before the server answers");
    s.apply(MyProfileEvent::ModeFailed);
    assert!(s.take_mode_failed());
    assert!(!s.take_mode_failed());
    assert!(
        s.mode().is_busy(),
        "a failed change goes back to the old mode"
    );
}

fn signed_in() -> crate::State {
    let mut s = crate::State::new();
    s.apply(crate::ClientEvent::LoggedIn(crate::Account {
        user_id: crate::UserId::new("1"),
        display_name: "Lan".into(),
        phone: None,
        avatar_url: None,
    }));
    s
}

#[test]
fn switching_to_busy_is_shown_at_once_and_taken_back_on_failure() {
    let mut s = signed_in();
    assert!(
        crate::State::new().set_user_mode(UserMode::Busy).is_none(),
        "signed out"
    );
    assert_eq!(s.set_user_mode(UserMode::Available), None, "already online");
    let command = s.set_user_mode(UserMode::Busy);
    assert_eq!(
        command,
        Some(crate::Command::MyProfile(MyProfileCommand::SetMode(
            UserMode::Busy
        )))
    );
    assert!(s.user_mode().is_busy());
    assert_eq!(s.set_user_mode(UserMode::Busy), None, "no second request");
    s.apply(crate::ClientEvent::MyProfile(MyProfileEvent::ModeFailed));
    assert!(!s.user_mode().is_busy());
    assert!(s.my_profile_mut().take_mode_failed());
    // Away is offered as online only.
    assert_eq!(s.set_user_mode(UserMode::Away), None);
}

#[test]
fn a_refreshed_account_replaces_the_signed_in_one() {
    let mut s = signed_in();
    s.apply(crate::ClientEvent::MyProfile(MyProfileEvent::Account(
        crate::Account {
            user_id: crate::UserId::new("1"),
            display_name: "Lan Anh".into(),
            phone: None,
            avatar_url: Some("https://x/a.jpg".into()),
        },
    )));
    let a = s.account().unwrap();
    assert_eq!(a.display_name, "Lan Anh");
    assert_eq!(a.avatar_url.as_deref(), Some("https://x/a.jpg"));
    // Another account's refresh is ignored.
    s.apply(crate::ClientEvent::MyProfile(MyProfileEvent::Account(
        crate::Account {
            user_id: crate::UserId::new("2"),
            display_name: "Other".into(),
            phone: None,
            avatar_url: None,
        },
    )));
    assert_eq!(s.account().unwrap().display_name, "Lan Anh");
}

#[test]
fn update_and_avatar_requests_mark_the_state_as_saving() {
    let mut s = signed_in();
    let bad = ProfileEdit {
        name: String::new(),
        ..edit("x")
    };
    assert_eq!(
        s.update_my_profile(bad, TODAY),
        Err(EditProblem::NameMissing)
    );
    assert!(!s.my_profile().saving());
    assert!(s.update_my_profile(edit("Lan"), TODAY).is_ok());
    assert!(s.my_profile().saving());
    s.apply(crate::ClientEvent::MyProfile(MyProfileEvent::Saved {
        avatar: false,
    }));
    assert!(!s.my_profile().saving());
    let c = s.set_my_avatar(vec![1], Crop::centred(300, 300));
    assert!(matches!(
        c,
        crate::Command::MyProfile(MyProfileCommand::SetAvatar { .. })
    ));
    assert!(s.my_profile().saving());
}
