use super::*;
use egui::Color32;
use zalor_model::{Account, ClientEvent, MyProfile, MyProfileEvent, UserId};

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("1"),
        display_name: "Lan".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::MyProfile(MyProfileEvent::Loaded(MyProfile {
        gender: Some(Gender::Female),
        birthday: Some(zalor_model::Birthday {
            day: 3,
            month: 2,
            year: Some(1999),
        }),
        ..MyProfile::default()
    })));
    s
}

#[test]
fn the_dialog_starts_from_the_profile_and_is_not_dirty() {
    let d = EditDialog::new(&state());
    assert_eq!(d.name, "Lan");
    assert_eq!((d.day, d.month, d.year), (3, 2, 1999));
    assert!(!d.dirty());
    assert!(!d.can_save());
}

#[test]
fn saving_needs_a_change_and_a_name() {
    let mut d = EditDialog::new(&state());
    d.name = "Lan Anh".into();
    assert!(d.can_save());
    d.name = " \u{1}".into();
    assert!(d.dirty());
    assert!(!d.can_save(), "an empty name cannot be saved");
    d.name = "Lan".into();
    d.gender = Some(Gender::Male);
    assert!(d.can_save());
}

#[test]
fn submit_checks_then_asks_the_client() {
    let mut s = state();
    let mut d = EditDialog::new(&s);
    d.name = "Lan Anh".into();
    d.year = 2020;
    assert!(d.submit(&mut s).is_none());
    assert_eq!(d.problem, Some(EditProblem::BirthdayInvalid));
    assert!(d.birthday_error().is_some());
    d.year = 1999;
    let command = d.submit(&mut s).expect("valid");
    assert!(matches!(
        command,
        zalor_model::Command::MyProfile(zalor_model::MyProfileCommand::Update(ref e))
            if e.name == "Lan Anh" && e.dob_wire().as_deref() == Some("1999-02-03")
    ));
    assert!(d.sent);
    assert!(s.my_profile().saving());
}

#[test]
fn a_missing_name_is_reported_inline() {
    let mut s = state();
    let mut d = EditDialog::new(&s);
    d.name = String::new();
    assert!(d.submit(&mut s).is_none());
    assert_eq!(d.name_error(), Some(t("myprofile.err_name_required")));
}

#[test]
fn server_refusals_are_worded_per_field() {
    let mut d = EditDialog::new(&state());
    d.failure = Some(EditFailure::Name);
    assert_eq!(d.name_error(), Some(t("myprofile.err_name")));
    assert_eq!(d.general_error(), None);
    d.failure = Some(EditFailure::Birthday);
    assert!(d.birthday_error().is_some());
    d.failure = Some(EditFailure::Network);
    assert_eq!(d.general_error(), Some(t("myprofile.err_network")));
}

fn png(w: u32, h: u32) -> Vec<u8> {
    // Noise so the file is not tiny.
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x * 7 + y * 13) as u8, (x ^ y) as u8, (x * y) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn pictures_are_checked_before_they_are_shown() {
    let ok = inspect(png(300, 260)).unwrap();
    assert_eq!((ok.width, ok.height), (300, 260));
    assert!(ok.preview.size[0] <= PREVIEW_SIDE as usize);
    assert_eq!(
        inspect(vec![0; 100]).err(),
        Some(LoadError::Problem(AvatarProblem::TooSmallFile))
    );
    assert_eq!(
        inspect(png(200, 400)).err(),
        Some(LoadError::Problem(AvatarProblem::TooSmallPicture))
    );
    assert_eq!(inspect(vec![7; 20_000]).err(), Some(LoadError::Unreadable));
}

#[test]
fn requests_are_queued_on_the_context() {
    let ctx = Context::default();
    request(&ctx, Request::EditProfile);
    request(&ctx, Request::ChangeAvatar);
    assert_eq!(
        take_requests(&ctx),
        vec![Request::EditProfile, Request::ChangeAvatar]
    );
    assert!(take_requests(&ctx).is_empty());
}

#[test]
fn the_avatar_dialog_works_under_a_finger_at_every_size() {
    let (model, _commands) = crate::responsive_tests::signed_in_model();
    let mut profile = MyProfileUi {
        avatar: Some(AvatarDialog {
            // No file dialog: a picture is already chosen.
            pick: None,
            load: None,
            picture: Some((
                Loaded {
                    bytes: Vec::new(),
                    width: 640,
                    height: 480,
                    preview: egui::ColorImage::filled([4, 3], Color32::GRAY),
                },
                None,
            )),
            zoom: 1.0,
            cx: 0.5,
            cy: 0.5,
            error: None,
            sent: false,
            baseline: 0,
            cancelled: false,
        }),
        ..MyProfileUi::default()
    };
    crate::responsive_tests::fits_a_finger("avatar", |ui| {
        profile.show(ui.ctx(), &mut model.lock());
    });
    assert!(profile.avatar.is_some(), "still open");
}
