//! Calendar files from and for the agenda: import, export and one item to share. Only what the
//! user picks is read or written; nothing is sent anywhere. The web build has no files to use.

use egui::Ui;
use zalor_model::{AgendaItem, State};

use crate::model::ModelCore;

pub(super) const CAN_SHARE: bool = cfg!(not(target_arch = "wasm32"));

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::Files;

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct Files;

#[cfg(target_arch = "wasm32")]
impl Files {
    pub(super) fn poll(&mut self, _: &mut ModelCore) {}
    pub(super) fn buttons(&mut self, _: &mut Ui, _: &ModelCore) {}
    pub(super) fn share(&mut self, _: &State, _: &AgendaItem) {}
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::Read as _;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, TryRecvError};

    use zalor_model::planner::ics;

    use super::{AgendaItem, ModelCore, State, Ui};
    use crate::attach::pick::{PickKind, spawn_dialog};
    use crate::components::button::Button;
    use crate::components::note;
    use crate::components::touch_rows;
    use crate::i18n::{t, tf};
    use crate::time_fmt;

    #[derive(Default)]
    pub(in super::super) struct Files {
        picking: Option<Receiver<Vec<PathBuf>>>,
        said: Option<String>,
    }

    /// The text of a picked file, no more than a calendar may be.
    fn read(path: &std::path::Path) -> Option<String> {
        let mut bytes = Vec::new();
        let max = ics::MAX_BYTES as u64;
        std::fs::File::open(path)
            .ok()?
            .take(max + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= max).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// What an import did, naming what it did not take.
    pub(super) fn said(added: usize, skipped: &[String]) -> String {
        let mut words = tf("agenda.imported", &[("n", &added.to_string())]);
        if !skipped.is_empty() {
            let named: Vec<&str> = skipped
                .iter()
                .map(String::as_str)
                .filter(|t| !t.is_empty())
                .take(3)
                .collect();
            words.push('\n');
            words.push_str(&tf(
                "agenda.skipped",
                &[
                    ("n", &skipped.len().to_string()),
                    ("names", &named.join(", ")),
                ],
            ));
        }
        words
    }

    /// Asks where to keep `text`.
    #[cfg_attr(
        target_os = "android",
        expect(
            clippy::needless_pass_by_value,
            reason = "the desktop's dialog thread takes the text"
        )
    )]
    fn save(text: String) {
        #[cfg(not(target_os = "android"))]
        {
            let spawned = std::thread::Builder::new()
                .name("zalor-ics-save".into())
                .spawn(move || {
                    let dialog = rfd::FileDialog::new().set_file_name("zalor-agenda.ics");
                    if let Some(path) = dialog.save_file()
                        && let Err(e) = std::fs::write(path, text)
                    {
                        log::warn!("cannot write the calendar file: {e}");
                    }
                });
            if let Err(e) = spawned {
                log::warn!("cannot open the save dialog: {e}");
            }
        }
        #[cfg(target_os = "android")]
        if let Err(e) = crate::files::open_calendar_file(&text) {
            log::warn!("could not write the calendar file: {e}");
        }
    }

    impl Files {
        pub(in super::super) fn poll(&mut self, core: &mut ModelCore) {
            let Some(rx) = &self.picking else { return };
            let paths = match rx.try_recv() {
                Ok(paths) => paths,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Vec::new(),
            };
            self.picking = None;
            let Some(path) = paths.first() else { return };
            let now = time_fmt::now();
            let events =
                read(path).and_then(|text| ics::import(&text, now.millis(), &time_fmt::offset_at));
            self.said = Some(match events {
                Some(read) => {
                    let added = core.state_mut().import_reminders(read.events);
                    core.reschedule();
                    said(added, &read.skipped)
                }
                None => t("agenda.import_failed").to_owned(),
            });
        }

        pub(in super::super) fn buttons(&mut self, ui: &mut Ui, core: &ModelCore) {
            ui.horizontal_wrapped(|ui| {
                touch_rows(ui);
                if Button::secondary(t("agenda.import")).show(ui).clicked() {
                    self.said = None;
                    self.picking = Some(spawn_dialog(PickKind::Files));
                }
                if Button::secondary(t("agenda.export")).show(ui).clicked() {
                    let now = time_fmt::now().millis();
                    let zone = &time_fmt::offset_at;
                    let events = core.state().calendar_events(now, zone);
                    save(ics::export(&events, now, zone));
                }
            });
            if let Some(said) = &self.said {
                note::muted(ui, said);
            }
        }

        /// Hands one item to the calendar app, or whoever opens calendar files.
        pub(in super::super) fn share(&mut self, state: &State, item: &AgendaItem) {
            let Some(event) = state.calendar_event(item) else {
                return;
            };
            let now = time_fmt::now().millis();
            let text = ics::export(&[event], now, &time_fmt::offset_at);
            if let Err(e) = crate::files::open_calendar_file(&text) {
                log::warn!("could not write the calendar file: {e}");
                self.said = Some(t("agenda.share_failed").to_owned());
            }
        }
    }
}
