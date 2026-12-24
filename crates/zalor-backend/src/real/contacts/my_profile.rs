//! The account's own profile on the real client (`docs/re/my-profile.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Update` | `profile/update` (12075), then `me-v2` again |
//! | `SetAvatar` | `profile/upavatar` (11819), then `me-v2` again 3 s later |
//! | `SetMode` | `profile/mode` (11865) |
//! | `LoadAvatarHistory` | `avatar-list` (12451) |
//! | `ReuseAvatar` | `reuse-avatar` (12453), then `me-v2` again 3 s later |
//!
//! Every call is unverified (taken from the PC bundle, not captured). The profile is read once at
//! sign-in ([`loaded`], from the `me-v2` answer the login already has).

use std::sync::Arc;
use std::time::Duration;

use zalo_client::api::my_profile::{SetUserMode, UpdateProfile, UploadAvatar, codes};
use zalo_client::api::profile_media::{ListAvatarHistory, ReuseAvatar};
use zalo_client::api::{GetMe, MeResp};
use zalo_client::{Error, Transport};
use zalor_model::my_profile::avatar;
use zalor_model::{
    AvatarCursor, Birthday, ClientEvent, Crop, EditFailure, Gender, MyProfile, MyProfileCommand,
    MyProfileEvent, OldAvatar, ProfileEdit, UserMode,
};

use super::{Live, map, photo};

/// The profile is read again this long after a picture upload (`setTimeout(checkAuth, 3e3)`).
const RELOAD_AFTER_AVATAR: Duration = Duration::from_secs(3);

/// The profile fields of a `me-v2` answer.
pub(in crate::real) fn loaded(me: &MeResp) -> MyProfile {
    let p = &me.profile;
    MyProfile {
        gender: match p.gender {
            0 => Some(Gender::Male),
            1 => Some(Gender::Female),
            _ => None,
        },
        birthday: Birthday::parse(&p.sdob, p.dob.as_i64().unwrap_or(0)),
        mode: UserMode::from_wire(p.user_mode),
        status: p.status.clone(),
        username: p.username.clone(),
        cover_url: super::contacts::cover(&p.cover),
    }
}

/// How the profile modal words a failed save (`handleUpdateProfileError`). `avatar` is a picture
/// upload, whose other failures are `STR_TOAST_UPLOAD_FAILED`.
pub(in crate::real) fn failure(e: &Error, avatar: bool) -> EditFailure {
    match e.api_code().map(zalo_client::ApiCode::code) {
        Some(codes::INVALID_NAME) => EditFailure::Name,
        Some(codes::INVALID_DOB) => EditFailure::Birthday,
        Some(codes::INVALID_PARAM) => EditFailure::Data,
        Some(codes::AVATAR_SIZE_TOO_SMALL) => EditFailure::AvatarFileTooSmall,
        Some(codes::AVATAR_DIMENSION_TOO_SMALL) => EditFailure::AvatarPictureTooSmall,
        _ if avatar => EditFailure::AvatarUpload,
        _ if matches!(e, Error::Transport(_)) => EditFailure::Network,
        _ => EditFailure::Other,
    }
}

/// Emits the profile read at sign-in.
pub(in crate::real) fn announce<T: Transport + 'static>(live: &Live<T>, me: &MeResp) {
    live.emit(ClientEvent::MyProfile(MyProfileEvent::Loaded(loaded(me))));
}

pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: MyProfileCommand,
) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: MyProfileCommand) {
    match command {
        MyProfileCommand::Update(edit) => update(&live, &edit).await,
        MyProfileCommand::SetAvatar { file, crop } => set_avatar(&live, file, crop).await,
        MyProfileCommand::LoadAvatarHistory(from) => avatar_history(&live, from).await,
        MyProfileCommand::ReuseAvatar { id } => reuse_avatar(&live, id).await,
        MyProfileCommand::SetMode(mode) => {
            let call = SetUserMode { mode: mode.wire() };
            let event = match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => MyProfileEvent::ModeSet(mode),
                Err(e) => {
                    log::warn!("changing the online mode failed: {e}");
                    MyProfileEvent::ModeFailed
                }
            };
            live.emit(ClientEvent::MyProfile(event));
        }
    }
}

/// One page of earlier pictures (`avatar-list`).
async fn avatar_history<T: Transport + 'static>(live: &Live<T>, from: Option<AvatarCursor>) {
    let call = from.map_or_else(ListAvatarHistory::default, |c| ListAvatarHistory {
        page: c.page,
        album_id: c.album_id,
        photo_id: c.photo_id,
        ..ListAvatarHistory::default()
    });
    let event = match live.api.call_api(&call, &live.codec).await {
        Ok(answer) => {
            let next = answer.has_more().then(|| AvatarCursor {
                page: call.page + 1,
                album_id: answer.album_id.to_string(),
                photo_id: answer.next_photo_id.to_string(),
            });
            MyProfileEvent::AvatarHistory {
                photos: answer
                    .photos
                    .into_iter()
                    .filter(|p| !p.url.is_empty())
                    .map(|p| OldAvatar {
                        id: p.photo_id.to_string(),
                        thumb_url: if p.thumbnail.is_empty() {
                            p.url.clone()
                        } else {
                            p.thumbnail
                        },
                        url: p.url,
                    })
                    .collect(),
                next,
            }
        }
        Err(e) => {
            log::warn!("loading the earlier profile pictures failed: {e}");
            MyProfileEvent::AvatarHistoryFailed
        }
    };
    live.emit(ClientEvent::MyProfile(event));
}

/// Makes an earlier picture the current one (`reuse-avatar`), then reads the profile again.
async fn reuse_avatar<T: Transport + 'static>(live: &Live<T>, id: String) {
    let call = ReuseAvatar { photo_id: id };
    let event = match live.api.call_api_raw(&call, &live.codec).await {
        Ok(_) => {
            tokio::time::sleep(RELOAD_AFTER_AVATAR).await;
            reload(live).await;
            MyProfileEvent::Saved { avatar: true }
        }
        Err(e) => {
            log::warn!("reusing a profile picture failed: {e}");
            MyProfileEvent::Failed(failure(&e, true))
        }
    };
    live.emit(ClientEvent::MyProfile(event));
}

async fn update<T: Transport + 'static>(live: &Live<T>, edit: &ProfileEdit) {
    let (Some(gender), Some(dob)) = (edit.gender_wire(), edit.dob_wire()) else {
        live.emit(ClientEvent::MyProfile(MyProfileEvent::Failed(
            EditFailure::Data,
        )));
        return;
    };
    let call = UpdateProfile {
        name: edit.sent_name(),
        gender,
        dob,
    };
    match live.api.call_api_raw(&call, &live.codec).await {
        Ok(_) => {
            reload(live).await;
            live.emit(ClientEvent::MyProfile(MyProfileEvent::Saved {
                avatar: false,
            }));
        }
        Err(e) => {
            log::warn!("updating the profile failed: {e}");
            live.emit(ClientEvent::MyProfile(MyProfileEvent::Failed(failure(
                &e, false,
            ))));
        }
    }
}

/// What a picture becomes before upload: the chosen square, cut down to
/// [`avatar::MAX_SIDE`] and encoded under [`avatar::MAX_UPLOAD_BYTES`]. Returns the upload and
/// the chosen picture's size.
pub(in crate::real) fn prepare(
    file: &[u8],
    crop: Crop,
) -> Result<(UploadAvatar, (u32, u32)), String> {
    let img = zalor_ui::picture::decode_own(file).map_err(|e| e.to_string())?;
    let origin = (img.width(), img.height());
    if img.width() < avatar::MIN_SIDE || img.height() < avatar::MIN_SIDE {
        return Err(zalor_ui::i18n::t("err.picture_small").to_owned());
    }
    // The square the user framed, kept inside the picture.
    let side = crop.side.clamp(1, origin.0.min(origin.1));
    let x = crop.x.min(origin.0 - side);
    let y = crop.y.min(origin.1 - side);
    let img = photo::fit(img.crop_imm(x, y, side, side), avatar::MAX_SIDE);
    let jpeg = photo::encode_jpeg_under(&img, avatar::MAX_UPLOAD_BYTES)?;
    let up = UploadAvatar {
        client_id: map::now().0,
        origin,
        processed: (img.width(), img.height()),
        jpeg,
    };
    Ok((up, origin))
}

async fn set_avatar<T: Transport + 'static>(live: &Arc<Live<T>>, file: Vec<u8>, crop: Crop) {
    let failed = |f: EditFailure| {
        live.emit(ClientEvent::MyProfile(MyProfileEvent::Failed(f)));
    };
    let prepared = tokio::task::spawn_blocking(move || prepare(&file, crop)).await;
    let up = match prepared {
        Ok(Ok((up, _))) => up,
        Ok(Err(e)) => {
            log::warn!("the new avatar could not be prepared: {e}");
            return failed(EditFailure::AvatarUpload);
        }
        Err(e) => {
            log::warn!("the avatar task failed: {e}");
            return failed(EditFailure::AvatarUpload);
        }
    };
    match live
        .api
        .call(&up.request(live.api.info()), &live.codec)
        .await
    {
        Ok(_) => {
            live.emit(ClientEvent::MyProfile(MyProfileEvent::Saved {
                avatar: true,
            }));
            let live = live.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RELOAD_AFTER_AVATAR).await;
                reload(&live).await;
            });
        }
        Err(e) => {
            log::warn!("uploading the avatar failed: {e}");
            failed(failure(&e, true));
        }
    }
}

/// Reads `me-v2` again and tells the model the account's name and picture and the profile.
async fn reload<T: Transport + 'static>(live: &Live<T>) {
    match live.api.call_api(&GetMe::default(), &live.codec).await {
        Ok(me) => {
            let account = map::account(&live.uid, Some(&me));
            live.names().insert_user(&live.uid, &account.display_name);
            live.emit(ClientEvent::MyProfile(MyProfileEvent::Account(account)));
            announce(live, &me);
        }
        Err(e) => log::warn!("reading the profile again failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn me(v: &serde_json::Value) -> MeResp {
        serde_json::from_value(json!({ "profile": v })).unwrap()
    }

    #[test]
    fn the_profile_comes_from_me() {
        let p = loaded(&me(&json!({
            "gender": 1, "sdob": "03/02/1999", "dob": "918000000",
            "user_mode": 2, "status": "hello"
        })));
        assert_eq!(p.gender, Some(Gender::Female));
        assert_eq!(
            p.birthday,
            Some(Birthday {
                day: 3,
                month: 2,
                year: Some(1999)
            })
        );
        assert!(p.mode.is_busy());
        assert_eq!(p.status, "hello");

        let p = loaded(&me(&json!({"gender": 0, "dob": "918000000"})));
        assert_eq!(p.gender, Some(Gender::Male));
        assert_eq!(p.birthday.map(|b| (b.day, b.month)), Some((3, 2)));
        assert_eq!(p.mode, UserMode::Available);

        let p = loaded(&me(&json!({"gender": 7})));
        assert_eq!(p.gender, None);
        assert_eq!(p.birthday, None);
    }

    #[test]
    fn failures_follow_the_bundles_codes() {
        let api = |code| Error::api(code, "x", None);
        assert_eq!(failure(&api(18035), false), EditFailure::Name);
        assert_eq!(failure(&api(18075), false), EditFailure::Birthday);
        assert_eq!(failure(&api(18025), false), EditFailure::Data);
        assert_eq!(failure(&api(207), true), EditFailure::AvatarFileTooSmall);
        assert_eq!(failure(&api(208), true), EditFailure::AvatarPictureTooSmall);
        assert_eq!(failure(&api(1234), true), EditFailure::AvatarUpload);
        assert_eq!(failure(&api(1234), false), EditFailure::Other);
        let net = Error::Transport(zalo_client::TransportError::Timeout);
        assert_eq!(failure(&net, false), EditFailure::Network);
        assert_eq!(failure(&net, true), EditFailure::AvatarUpload);
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, 7])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_picture_is_cropped_cut_down_and_encoded() {
        let file = png(2000, 1500);
        let crop = Crop {
            x: 100,
            y: 50,
            side: 1400,
        };
        let (up, origin) = prepare(&file, crop).unwrap();
        assert_eq!(origin, (2000, 1500));
        assert_eq!(up.origin, (2000, 1500));
        assert_eq!(up.processed, (1280, 1280));
        assert_eq!(&up.jpeg[..2], &[0xff, 0xd8]);
        assert!(up.jpeg.len() as u64 <= avatar::MAX_UPLOAD_BYTES);
    }

    #[test]
    fn a_crop_outside_the_picture_is_pulled_in() {
        let file = png(500, 400);
        let (up, _) = prepare(
            &file,
            Crop {
                x: 400,
                y: 390,
                side: 900,
            },
        )
        .unwrap();
        assert_eq!(up.processed, (400, 400));
    }

    #[test]
    fn small_pictures_are_refused() {
        assert!(prepare(&png(200, 600), Crop::centred(200, 600)).is_err());
        assert!(prepare(b"not an image", Crop::centred(300, 300)).is_err());
    }
}
