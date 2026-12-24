//! The account's own profile on [`State`] (`crate::my_profile`).

use super::State;
use crate::contacts::Date;
use crate::event::Command;
use crate::my_profile::{
    Crop, EditProblem, MyProfileCommand, MyProfileEvent, MyProfileState, ProfileEdit, UserMode,
};

impl State {
    pub fn my_profile(&self) -> &MyProfileState {
        &self.my_profile
    }

    pub fn my_profile_mut(&mut self) -> &mut MyProfileState {
        &mut self.my_profile
    }

    /// The account's online mode: busy mutes message notifications.
    pub fn user_mode(&self) -> UserMode {
        self.my_profile.mode()
    }

    pub(super) fn apply_my_profile(&mut self, event: MyProfileEvent) {
        if let Some(account) = self.my_profile.apply(event)
            && self.account().is_some_and(|a| a.user_id == account.user_id)
        {
            self.session = super::Session::SignedIn(account);
        }
    }

    /// Asks to save `edit`, or says what is wrong with it (as the PC client's modal checks).
    pub fn update_my_profile(
        &mut self,
        edit: ProfileEdit,
        today: Date,
    ) -> Result<Command, EditProblem> {
        if let Some(problem) = edit.problem(today) {
            return Err(problem);
        }
        self.my_profile.begin();
        Ok(Command::MyProfile(MyProfileCommand::Update(edit)))
    }

    /// Asks to upload `file`, keeping the square `crop`.
    pub fn set_my_avatar(&mut self, file: Vec<u8>, crop: Crop) -> Command {
        self.my_profile.begin();
        Command::MyProfile(MyProfileCommand::SetAvatar { file, crop })
    }

    /// Asks for earlier profile pictures: the first page, or the one after what is loaded.
    pub fn load_avatar_history(&mut self, first: bool) -> Option<Command> {
        self.account()?;
        self.my_profile.begin_history(first).map(Command::MyProfile)
    }

    /// Makes the earlier picture `id` the profile picture again.
    pub fn reuse_avatar(&mut self, id: String) -> Command {
        self.my_profile.begin();
        Command::MyProfile(MyProfileCommand::ReuseAvatar { id })
    }

    /// Switches to `mode` (shown at once, taken back if the server refuses). Nothing when the
    /// mode is already `mode` or nobody is signed in. The PC client offers online and busy
    /// only: away counts as online.
    pub fn set_user_mode(&mut self, mode: UserMode) -> Option<Command> {
        self.account()?;
        let mode = mode.verified();
        if self.my_profile.mode().verified() == mode {
            return None;
        }
        self.my_profile.show_mode(mode);
        Some(Command::MyProfile(MyProfileCommand::SetMode(mode)))
    }
}

impl State {
    /// What arrived while busy, kept until the summary is closed.
    pub fn busy_stats(&self) -> &crate::busy::BusyStats {
        &self.busy
    }

    pub fn clear_busy_stats(&mut self) {
        self.busy.clear();
    }
}
