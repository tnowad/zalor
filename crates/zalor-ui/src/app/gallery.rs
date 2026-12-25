//! The Gallery section: the page's requests carried out, its held deletions, and the "On this
//! day" notification.

use std::sync::Arc;

use egui::{Context, Ui};

use super::UiApp;
use crate::gallery::{Action, Cx, GalleryPrefs};
use crate::model::ModelCore;
use crate::rail::Section;
use crate::{image_viewer, time_fmt};

impl UiApp {
    /// The gallery, in the whole content area.
    pub(super) fn gallery_section(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let mut commands: Vec<_> = core.state_mut().open_gallery().into_iter().collect();
        // Which chats block sharing decides what may be saved and forwarded.
        if core.state().sharing_read().is_none() {
            commands.extend(core.state_mut().request_sharing());
        }
        core.dispatch_all(commands);
        let cx = Cx {
            now: time_fmt::now().millis(),
            copies: cfg!(not(target_arch = "wasm32")) && self.desktop.is_some(),
            notifications: self
                .desktop
                .as_ref()
                .is_some_and(|d| d.hooks.notifies_on_this_day()),
            cloud: self.mode.single_pane()
                && crate::rail::bar_folds_storage(ui.ctx().content_rect().width(), core.state()),
        };
        let mut prefs = GalleryPrefs::clone(&self.app_prefs.gallery);
        let actions = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| self.gallery.show(ui, core.state(), &mut prefs, cx))
            .inner;
        if prefs != *self.app_prefs.gallery {
            self.app_prefs.gallery = Arc::new(prefs);
        }
        for action in actions {
            self.gallery_action(ui.ctx(), core, action);
        }
    }

    /// What follows every frame, whichever section shows: deletions whose time is up, and the
    /// day's notification.
    pub(super) fn drive_gallery(&mut self, ctx: &Context, core: &mut ModelCore) {
        let locked = self.lock.is_locked();
        if let Some(action) = self.gallery.drive(ctx, core.state(), locked) {
            self.gallery_action(ctx, core, action);
        }
        self.gallery_notice(core, locked);
    }

    fn gallery_notice(&mut self, core: &mut ModelCore, locked: bool) {
        let prefs = &self.app_prefs.gallery;
        if !prefs.notify || !prefs.on_this_day || !self.app_prefs.notify.enabled || locked {
            return;
        }
        let now = time_fmt::now().millis();
        let today = crate::gallery::day_number(now);
        if prefs.notified_day == today || core.state().account().is_none() {
            return;
        }
        let commands = core.state_mut().open_gallery();
        core.dispatch_all(commands);
        // The list of hidden chats and the history must both be known.
        if core.state().gallery().loading() || core.state().conversations().next().is_none() {
            return;
        }
        let count = crate::gallery::memories(core.state(), prefs, now);
        if count == 0 {
            return;
        }
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        desktop.hooks.on_this_day(count);
        Arc::make_mut(&mut self.app_prefs.gallery).notified_day = today;
    }

    fn gallery_action(&mut self, ctx: &Context, core: &mut ModelCore, action: Action) {
        match action {
            Action::Jump(conv, msg) => {
                let to = super::leave::Leave::chat(conv, Some(msg), Some(Section::Messages));
                self.leave(core, to);
            }
            Action::Save(files) => {
                for (url, name) in files {
                    #[cfg(not(target_arch = "wasm32"))]
                    let command = self
                        .file_jobs
                        .download_to_folder(core.state_mut(), &url, &name);
                    #[cfg(target_arch = "wasm32")]
                    let command = core.state_mut().save_file(&url, &name);
                    core.dispatch_all(command);
                }
            }
            Action::Forward {
                picks,
                targets,
                note,
            } => {
                let command = core.state_mut().gallery_forward(&picks, &targets, &note);
                core.dispatch_all(command);
            }
            Action::DeleteForMe(picks) => {
                let command = core.state_mut().gallery_delete_for_me(&picks);
                core.dispatch_all(command);
            }
            Action::RemoveCopies(urls) => {
                let account = core
                    .state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned());
                if let (Some(desktop), Some(account)) = (&mut self.desktop, account) {
                    let job = crate::StorageJob::DeleteItems(urls);
                    desktop
                        .hooks
                        .storage_request(crate::StorageRequest { account, job });
                }
            }
            Action::FindSimilar => {
                let command = core.state_mut().find_similar_pictures();
                core.dispatch_all(command);
            }
            Action::CloseSimilar => core.state_mut().forget_similar_pictures(),
            Action::CloudStorage => {
                self.leave(core, super::leave::Leave::Section(Section::Cloud));
            }
            Action::View(items, at) => image_viewer::open(ctx, items, at),
            Action::Video(url, name) => {
                #[cfg(not(target_arch = "wasm32"))]
                let command = crate::video_viewer::open(ctx, core.state_mut(), &url, &name);
                #[cfg(target_arch = "wasm32")]
                let command = core.state_mut().open_file(&url, &name);
                core.dispatch_all(command);
            }
        }
    }
}

#[cfg(test)]
impl UiApp {
    /// Shows the Gallery section, for the screenshots.
    pub(crate) fn show_gallery(&mut self) {
        self.section = Section::Gallery;
    }

    /// Opens the review of look-alike pictures.
    pub(crate) fn show_gallery_review(&mut self) {
        self.gallery.review_similar();
    }
}
