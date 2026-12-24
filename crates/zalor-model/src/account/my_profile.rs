//! The account's own profile: editing it and the online mode (`docs/re/my-profile.md`).
//!
//! Follows the PC client's profile modal (`UPDATE_PROFILE`, `_handleSubmit` and the
//! `updateProfileMe` controller; `CHANGE_AVT`'s `useImagePicker`, `useSubmitImage`) and its
//! avatar menu (`USER_MODE`, `onChangeMode`).

use crate::contacts::{Birthday, Date, Gender};

/// The youngest an account may be (`profile.min_age_limit`): the birthday picker stops at
/// this many years before the current one.
pub const MIN_AGE_YEARS: i32 = 14;
/// The earliest birth year offered.
pub const MIN_BIRTH_YEAR: i32 = 1900;

/// Avatar limits (`update_avatar` in the bundle's config).
pub mod avatar {
    /// Pictures under this many bytes are refused (`min_size_kb` 7).
    pub const MIN_BYTES: u64 = 7 * 1024;
    /// Files of this many bytes or more are refused (`max_local_size` 30, in MB).
    pub const MAX_BYTES: u64 = 30_000_000;
    /// Pictures narrower or shorter than this are refused (`min_width`, `min_height`).
    pub const MIN_SIDE: u32 = 240;
    /// The uploaded picture is cut down to this side (`resize_dimension`).
    pub const MAX_SIDE: u32 = 1280;
    /// ... and to this many bytes (`limit_size` 1.4, in MB).
    pub const MAX_UPLOAD_BYTES: u64 = 1_400_000;
}

/// Whether the account shows as online, away, busy or invisible (`USER_MODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UserMode {
    #[default]
    Available,
    Away,
    Busy,
    Invisible,
}

impl UserMode {
    /// The wire value (`USER_MODE`: 0, 1, 2, 3).
    pub const fn wire(self) -> i64 {
        match self {
            Self::Available => 0,
            Self::Away => 1,
            Self::Busy => 2,
            Self::Invisible => 3,
        }
    }

    /// The mode for a profile's `user_mode`; anything unknown is available.
    pub const fn from_wire(value: i64) -> Self {
        match value {
            1 => Self::Away,
            2 => Self::Busy,
            3 => Self::Invisible,
            _ => Self::Available,
        }
    }

    /// `verifyUserMode`: the PC client maps away to available (it only offers the two).
    #[must_use]
    pub const fn verified(self) -> Self {
        match self {
            Self::Away => Self::Available,
            other => other,
        }
    }

    /// Busy mode mutes message notifications and their sound.
    pub const fn is_busy(self) -> bool {
        matches!(self, Self::Busy)
    }
}

/// What the profile modal edits: name, gender and birthday.
#[derive(Clone, PartialEq, Eq)]
pub struct ProfileEdit {
    pub name: String,
    pub gender: Option<Gender>,
    /// A full date; the server stores `YYYY-MM-DD`.
    pub birthday: Option<Date>,
}

zalo_redact::redacted_debug!(
    struct ProfileEdit {}
);

/// Why a [`ProfileEdit`] cannot be sent (checked before the request, as the modal does).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditProblem {
    /// `STR_IMPORT_NAME`.
    NameMissing,
    /// `STR_TOAST_ERROR_INVALID_GENDER_VALUE`.
    GenderMissing,
    /// `STR_INVALID_BIRTHDAY`.
    BirthdayInvalid,
}

/// `stripInvalidChar`: control characters 0 to 7 are dropped from the name.
pub fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !('\u{0}'..='\u{7}').contains(c))
        .collect()
}

/// The latest birth year the picker offers when it is `today`.
pub const fn max_birth_year(today: Date) -> i32 {
    today.year - MIN_AGE_YEARS
}

/// Whether `date` is a real calendar day, not before 1900 and not after the latest year.
pub fn birthday_valid(date: Date, today: Date) -> bool {
    let Date { year, month, day } = date;
    (MIN_BIRTH_YEAR..=max_birth_year(today)).contains(&year)
        && (1..=12).contains(&month)
        && day >= 1
        && day <= days_in(year, month)
}

/// Days in `month` of `year`.
pub const fn days_in(year: i32, month: u8) -> u8 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl ProfileEdit {
    /// The first thing wrong with the edit, as the modal checks it.
    pub fn problem(&self, today: Date) -> Option<EditProblem> {
        if clean_name(&self.name).trim().is_empty() {
            Some(EditProblem::NameMissing)
        } else if self.gender.is_none() {
            Some(EditProblem::GenderMissing)
        } else if !self.birthday.is_some_and(|d| birthday_valid(d, today)) {
            Some(EditProblem::BirthdayInvalid)
        } else {
            None
        }
    }

    /// The name as sent: cleaned and trimmed.
    pub fn sent_name(&self) -> String {
        clean_name(&self.name).trim().to_owned()
    }

    /// The server's `gender` (0 male, 1 female).
    pub fn gender_wire(&self) -> Option<i64> {
        self.gender.map(|g| match g {
            Gender::Male => 0,
            Gender::Female => 1,
        })
    }

    /// The server's `dob`: `YYYY-MM-DD`.
    pub fn dob_wire(&self) -> Option<String> {
        self.birthday
            .map(|d| format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))
    }
}

/// A square cut out of a picture, in the picture's own pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub side: u32,
}

impl Crop {
    /// The biggest centred square of a `width` x `height` picture.
    pub fn centred(width: u32, height: u32) -> Self {
        let side = width.min(height);
        Self {
            x: (width - side) / 2,
            y: (height - side) / 2,
            side,
        }
    }

    /// The square for a zoom of `zoom` (1 = the whole short side, bigger = closer) centred on
    /// the point `(cx, cy)` given as fractions of the picture, kept inside the picture.
    #[expect(
        clippy::cast_precision_loss,
        reason = "picture sides are far below 2^23"
    )]
    pub fn zoomed(width: u32, height: u32, zoom: f32, cx: f32, cy: f32) -> Self {
        let short = width.min(height);
        let zoom = zoom.max(1.0);
        // The side is at most the short side and at least 1, so these casts are exact enough.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let side = ((short as f32 / zoom).round() as u32).clamp(1, short);
        let place = |full: u32, centre: f32| -> u32 {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let at = (centre.clamp(0.0, 1.0) * full as f32 - side as f32 / 2.0)
                .round()
                .max(0.0) as u32;
            at.min(full - side)
        };
        Self {
            x: place(width, cx),
            y: place(height, cy),
            side,
        }
    }
}

/// Why a chosen picture is refused before any upload (`useImagePicker`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarProblem {
    /// Under 7 KB (`min_size_error`).
    TooSmallFile,
    /// 30 MB or more (`STR_TOAST_UPLOAD_FAILED`).
    TooLargeFile,
    /// Under 240 x 240 (`min_dimension_error`).
    TooSmallPicture,
}

/// Checks a chosen picture the way the picker does: the file size first, then its pixels.
pub fn check_avatar(file_bytes: u64, width: u32, height: u32) -> Option<AvatarProblem> {
    if file_bytes < avatar::MIN_BYTES {
        Some(AvatarProblem::TooSmallFile)
    } else if file_bytes >= avatar::MAX_BYTES {
        Some(AvatarProblem::TooLargeFile)
    } else if width < avatar::MIN_SIDE || height < avatar::MIN_SIDE {
        Some(AvatarProblem::TooSmallPicture)
    } else {
        None
    }
}

/// What the client is asked to do with the account's own profile.
#[derive(Clone, PartialEq, Eq)]
pub enum MyProfileCommand {
    /// Save name, gender and birthday (`profile/update`), then reload the profile.
    Update(ProfileEdit),
    /// Upload a new picture: the encoded file and the square to keep.
    SetAvatar { file: Vec<u8>, crop: Crop },
    /// Change the online mode (`profile/mode`).
    SetMode(UserMode),
    /// One page of earlier pictures; `None` is the first.
    LoadAvatarHistory(Option<AvatarCursor>),
    /// Make an earlier picture the current one.
    ReuseAvatar { id: String },
}

zalo_redact::redacted_debug!(
    enum MyProfileCommand {
        SetAvatar,
        SetMode,
        LoadAvatarHistory,
        ReuseAvatar,
    },
    nested { Update }
);

/// Why an edit failed, for the dialog to word (`handleUpdateProfileError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditFailure {
    /// `INVALID_ZALO_NAME`: `STR_INVALID_NAME`, `STR_TOAST_INVALID_NAME`.
    Name,
    /// `INVALID_DOB`: `STR_INVALID_BIRTHDAY`, `STR_TOAST_INVALID_BIRTH`.
    Birthday,
    /// `INVALID_PARAM`: `STR_INVALID_DATA`.
    Data,
    /// `AVA_SIZE_TOO_SMALL`.
    AvatarFileTooSmall,
    /// `AVA_DIMENSION_TOO_SMALL`.
    AvatarPictureTooSmall,
    /// Any other avatar failure: `STR_TOAST_UPLOAD_FAILED`.
    AvatarUpload,
    /// No network: `STR_CONNECTION_ERROR`.
    Network,
    /// Anything else: `STR_TOAST_ERROR`.
    Other,
}

/// What the client reports about the account's own profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MyProfileEvent {
    /// The profile as the server has it (after sign-in and after every change).
    Loaded(MyProfile),
    /// The account's name and picture, refreshed (after a change).
    Account(crate::Account),
    /// An [`MyProfileCommand::Update`] or [`MyProfileCommand::SetAvatar`] was accepted.
    Saved {
        avatar: bool,
    },
    /// It was refused or failed.
    Failed(EditFailure),
    /// A mode change was accepted.
    ModeSet(UserMode),
    /// The mode change failed (`STR_ERROR_UPDATE_USER_MODE`): back to the last confirmed mode.
    ModeFailed,
    AvatarHistory {
        photos: Vec<OldAvatar>,
        next: Option<AvatarCursor>,
    },
    AvatarHistoryFailed,
}

/// The account's profile fields the dialogs edit and show.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MyProfile {
    pub gender: Option<Gender>,
    pub birthday: Option<Birthday>,
    pub mode: UserMode,
    /// The status line (shown nowhere by the PC client either).
    pub status: String,
    /// Empty when the account has none.
    pub username: String,
    /// The profile cover; `None` for Zalo's default one.
    pub cover_url: Option<String>,
}

zalo_redact::redacted_debug!(
    struct MyProfile {}
);

/// One of the account's earlier profile pictures.
#[derive(Clone, PartialEq, Eq)]
pub struct OldAvatar {
    pub id: String,
    pub thumb_url: String,
    pub url: String,
}

zalo_redact::redacted_debug!(
    struct OldAvatar {}
);

/// Where the next page of earlier pictures starts.
#[derive(Clone, PartialEq, Eq)]
pub struct AvatarCursor {
    pub page: u32,
    pub album_id: String,
    pub photo_id: String,
}

zalo_redact::redacted_debug!(struct AvatarCursor { page });

/// The earlier pictures as loaded so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AvatarHistory {
    pub photos: Vec<OldAvatar>,
    pub next: Option<AvatarCursor>,
    pub loading: bool,
    pub failed: bool,
    /// A page has arrived.
    pub loaded: bool,
}

/// The model's state for the account's own profile.
#[derive(Clone, Debug, Default)]
pub struct MyProfileState {
    avatar_history: AvatarHistory,
    profile: MyProfile,
    /// The mode the server last confirmed (`profile.mode` is ahead of it while a change is out).
    confirmed_mode: UserMode,
    loaded: bool,
    saving: bool,
    failure: Option<EditFailure>,
    /// Counts accepted saves, so the dialog can tell one just happened.
    saved: u32,
    avatar_saved: u32,
    mode_failed: bool,
}

impl MyProfileState {
    pub fn avatar_history(&self) -> &AvatarHistory {
        &self.avatar_history
    }

    /// Starts loading a page (`first`: from the start) and returns the command; `None` while
    /// one is running or when there is no more.
    pub(crate) fn begin_history(&mut self, first: bool) -> Option<MyProfileCommand> {
        let history = &mut self.avatar_history;
        if history.loading {
            return None;
        }
        if first {
            *history = AvatarHistory::default();
        }
        if history.loaded && history.next.is_none() {
            return None;
        }
        history.loading = true;
        history.failed = false;
        Some(MyProfileCommand::LoadAvatarHistory(history.next.clone()))
    }

    pub fn profile(&self) -> &MyProfile {
        &self.profile
    }

    /// The profile has been read from the server at least once.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn mode(&self) -> UserMode {
        self.profile.mode
    }

    /// A save or an upload is in flight.
    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn failure(&self) -> Option<EditFailure> {
        self.failure
    }

    pub fn clear_failure(&mut self) {
        self.failure = None;
    }

    /// How many profile saves were accepted; changes when one is.
    pub fn saved(&self) -> u32 {
        self.saved
    }

    /// How many avatar uploads were accepted.
    pub fn avatar_saved(&self) -> u32 {
        self.avatar_saved
    }

    /// Whether a mode change failed since [`Self::take_mode_failed`] last said so.
    pub fn take_mode_failed(&mut self) -> bool {
        std::mem::take(&mut self.mode_failed)
    }

    /// Shows `mode` at once, before the server answers (the PC client does the same and goes
    /// back if the call fails).
    pub fn show_mode(&mut self, mode: UserMode) {
        self.profile.mode = mode;
    }

    /// Marks a request as sent.
    pub fn begin(&mut self) {
        self.saving = true;
        self.failure = None;
    }

    /// Applies what the client reported. Returns the refreshed account, for the caller to
    /// store.
    pub fn apply(&mut self, event: MyProfileEvent) -> Option<crate::Account> {
        match event {
            MyProfileEvent::Loaded(profile) => {
                self.confirmed_mode = profile.mode;
                self.profile = profile;
                self.loaded = true;
            }
            MyProfileEvent::Account(account) => return Some(account),
            MyProfileEvent::Saved { avatar } => {
                self.saving = false;
                self.failure = None;
                if avatar {
                    self.avatar_saved += 1;
                } else {
                    self.saved += 1;
                }
            }
            MyProfileEvent::Failed(failure) => {
                self.saving = false;
                self.failure = Some(failure);
            }
            MyProfileEvent::ModeSet(mode) => {
                self.profile.mode = mode;
                self.confirmed_mode = mode;
            }
            MyProfileEvent::AvatarHistory { photos, next } => {
                let history = &mut self.avatar_history;
                history.loading = false;
                history.failed = false;
                history.loaded = true;
                history.next = next;
                history.photos.extend(photos);
            }
            MyProfileEvent::AvatarHistoryFailed => {
                self.avatar_history.loading = false;
                self.avatar_history.failed = true;
            }
            MyProfileEvent::ModeFailed => {
                self.profile.mode = self.confirmed_mode;
                self.mode_failed = true;
            }
        }
        None
    }

    /// Forgets everything (sign-out, another account).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests;
