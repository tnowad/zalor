//! The Gallery section: the page's requests carried out, its held deletions, and the "On this
//! day" notification.

use std::sync::Arc;

use egui::{Context, Ui};

use super::UiApp;
use crate::gallery::{Action, Cx, GalleryPrefs};
use crate::model::ModelCore;
use crate::rail::Section;
use crate::{image_viewer, time_fmt};

/// How long quitting waits for files that were to be removed.
#[cfg(not(target_arch = "wasm32"))]
const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long before a held-back notification is tried again.
const RETRY: i64 = 10 * 60_000;

impl UiApp {
    /// The gallery, in the whole content area.
    pub(super) fn gallery_section(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let mut commands: Vec<_> = core.state_mut().open_gallery().into_iter().collect();
        // Which chats block sharing decides what may be saved and forwarded.
        if core.state().sharing_read() != Some(true) && !self.gallery.sharing_asked {
            self.gallery.sharing_asked = true;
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
        // Coming back to the section asks again for a list that could not be read.
        if self.section != Section::Gallery {
            self.gallery.sharing_asked = false;
        }
        let locked = self.lock.is_locked();
        if let Some(action) = self.gallery.drive(ctx, core.state(), locked) {
            self.gallery_action(ctx, core, action);
        }
        self.drive_removals(ctx, core);
        self.gallery_notice(ctx, core, locked);
    }

    fn gallery_notice(&mut self, ctx: &Context, core: &mut ModelCore, locked: bool) {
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
        // A muted chat brings nothing up.
        let mut shown = GalleryPrefs::clone(prefs);
        let mutes = &self.app_prefs.mutes;
        shown.left_out_chats.extend(
            core.state()
                .conversations()
                .filter(|c| mutes.is_muted(c.id.as_str(), now))
                .map(|c| c.id.clone()),
        );
        // Counted away from the screen, once a day.
        let count = self.gallery.count_memories(ctx, core.state(), &shown, now);
        let Some(count) = count.filter(|n| *n > 0) else {
            return;
        };
        if now < self.gallery_tried.saturating_add(RETRY) {
            return;
        }
        self.gallery_tried = now;
        let busy = core.state().user_mode().is_busy();
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        // Held back (do not disturb, the night): tried again later the same day.
        if desktop.hooks.on_this_day(count, busy) {
            Arc::make_mut(&mut self.app_prefs.gallery).notified_day = today;
        }
    }

    /// Deletions that wait because the storage job was running; also flushes the held one when
    /// the window is going away.
    pub(super) fn gallery_closing(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.gallery.flush();
        self.drive_gallery(ctx, core);
    }

    /// [`Self::gallery_closing`] before the process ends: what was shown as removed from the
    /// device is removed, waiting for the storage job for a bounded time.
    pub(super) fn gallery_exit(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.gallery_closing(ctx, core);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let until = std::time::Instant::now() + EXIT_WAIT;
            while std::time::Instant::now() < until {
                let Some(desktop) = &mut self.desktop else {
                    return;
                };
                if desktop.hooks.storage_status().busy {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                } else if self.gallery_removals.is_empty() {
                    return;
                } else {
                    self.drive_removals(ctx, core);
                }
            }
        }
    }

    fn drive_removals(&mut self, ctx: &Context, core: &ModelCore) {
        let account = core.state().account().map(|a| a.user_id.as_str());
        self.gallery_removals
            .retain(|r| account == Some(r.account.as_str()));
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        if self.gallery_removals.is_empty() && self.gallery_removing.is_none() {
            return;
        }
        let status = desktop.hooks.storage_status();
        // A request made while a job runs is ignored: it waits its turn.
        if !status.busy {
            if let Some(job) = self.gallery_removing.take() {
                report_removal(&mut self.gallery, &job, status.outcome);
            }
            if !self.gallery_removals.is_empty() {
                let next = self.gallery_removals.remove(0);
                self.gallery_removing = Some(next.clone());
                desktop.hooks.storage_request(next);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }

    pub(super) fn remove_files(&mut self, ctx: &Context, core: &ModelCore, job: crate::StorageJob) {
        let Some(account) = core.state().account() else {
            return;
        };
        let account = account.user_id.as_str().to_owned();
        self.gallery_removals
            .push(crate::StorageRequest { account, job });
        self.drive_removals(ctx, core);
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
                self.remove_files(ctx, core, crate::StorageJob::DeleteItems(urls));
            }
            Action::RemoveLookalikes(groups) => {
                self.remove_files(ctx, core, crate::StorageJob::DeleteCopies(groups));
            }
            Action::Check(picks) => {
                let command = core.state_mut().gallery_check(&picks);
                core.dispatch_all(command);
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

/// Says what a removal left behind.
fn report_removal(
    gallery: &mut crate::gallery::Gallery,
    job: &crate::StorageRequest,
    outcome: Option<crate::StorageOutcome>,
) {
    let account = zalor_model::UserId::new(job.account.as_str());
    match outcome {
        Some(crate::StorageOutcome::Partly { removed, left, .. }) => {
            gallery.removal_failed(&account, Some(removed), &left.0);
        }
        Some(crate::StorageOutcome::Failed { .. }) => {
            let asked = match &job.job {
                crate::StorageJob::DeleteItems(urls) => urls.clone(),
                crate::StorageJob::DeleteCopies(groups) => {
                    groups.iter().flat_map(|g| g.remove.clone()).collect()
                }
                _ => Vec::new(),
            };
            gallery.removal_failed(&account, None, &asked);
        }
        _ => {}
    }
}

#[cfg(test)]
impl UiApp {
    /// Shows the Gallery section, for the screenshots.
    pub(crate) fn show_gallery(&mut self) {
        self.section = Section::Gallery;
    }

    pub(crate) fn show_gallery_dialog(&mut self, which: &str) {
        self.gallery.show_dialog(which);
    }

    /// As after a removal that left a file behind.
    pub(crate) fn show_gallery_notice(&mut self) {
        self.gallery
            .removal_failed(&zalor_model::UserId::new("me"), Some(3), &["u".to_owned()]);
    }

    /// Opens the review of look-alike pictures.
    pub(crate) fn show_gallery_review(&mut self) {
        self.gallery.review_similar();
    }
}
