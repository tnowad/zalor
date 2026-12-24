//! The "Send to..." dialog of "Open with" and `zalor file...` launches: pick the chats that get
//! the files. The files then go the way dropped files do (`AttachUi::send_paths`).

use crate::components::button::Button;
use std::path::PathBuf;

use egui::{Align, Context, Layout, RichText, Ui, vec2};
use zalor_model::{ConvId, State};

use crate::forward_dialog::candidates;
use crate::i18n::{t, tf};
use crate::platform::Share;
use crate::{modal, picker, theme};

/// The most files one launch may carry; more are ignored (a file manager selection of thousands
/// would otherwise queue as many uploads).
pub const MAX_FILES: usize = 50;

/// The dialog's state while it is open.
pub struct SendToDialog {
    files: Vec<PathBuf>,
    /// Text another app shared, sent after the files.
    text: Option<String>,
    search: String,
    picked: Vec<String>,
}

/// What a frame of the dialog decided.
#[derive(Debug, PartialEq, Eq)]
pub enum SendToOutcome {
    Open,
    Cancelled,
    /// Send the files to these chats.
    Send(Vec<ConvId>),
}

impl SendToDialog {
    /// Keeps the files that exist and are not directories, at most [`MAX_FILES`]. `None` when
    /// nothing is left to send.
    pub fn new(files: Vec<PathBuf>) -> Option<Self> {
        let files: Vec<_> = files
            .into_iter()
            .filter(|p| p.is_file())
            .take(MAX_FILES)
            .collect();
        (!files.is_empty()).then(|| Self {
            files,
            text: None,
            search: String::new(),
            picked: Vec::new(),
        })
    }

    /// For another app's share: files, text or both. `None` when nothing is left to send.
    pub fn shared(share: Share) -> Option<Self> {
        let mut dialog = Self {
            files: Vec::new(),
            text: None,
            search: String::new(),
            picked: Vec::new(),
        };
        dialog.add_share(share);
        (!dialog.files.is_empty() || dialog.text.is_some()).then_some(dialog)
    }

    /// Adds another share to the open dialog; its text takes the place of an earlier one.
    pub fn add_share(&mut self, share: Share) {
        self.add_files(share.files);
        if let Some(text) = share.text {
            self.text = Some(text);
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Adds more files to the open dialog (a second "Open with" while it is still up).
    pub fn add_files(&mut self, more: Vec<PathBuf>) {
        for file in more {
            if file.is_file() && !self.files.contains(&file) && self.files.len() < MAX_FILES {
                self.files.push(file);
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, state: &State) -> SendToOutcome {
        let (send, closed) =
            modal::show(ctx, "zalor-send-to", t("sendto.title"), 420.0, true, |ui| {
                self.body(ui, state)
            });
        if send && !self.picked.is_empty() {
            SendToOutcome::Send(self.picked.iter().map(ConvId::new).collect())
        } else if closed {
            SendToOutcome::Cancelled
        } else {
            SendToOutcome::Open
        }
    }

    /// Everything that will be sent: the files and the shared text.
    fn summary(&self) -> String {
        let files = match self.files.as_slice() {
            [] => None,
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()),
            many => Some(tf("sendto.files", &[("n", &many.len().to_string())])),
        };
        let text = self.text.as_deref().map(|text| {
            let mut preview: String = text.chars().take(120).collect();
            if preview.len() < text.len() {
                preview.push('…');
            }
            preview
        });
        files.into_iter().chain(text).collect::<Vec<_>>().join("\n")
    }

    fn body(&mut self, ui: &mut Ui, state: &State) -> bool {
        let p = theme::palette(ui);
        let mut send = false;
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(
                RichText::new(self.summary())
                    .color(p.text_secondary)
                    .italics(),
            );
        });
        ui.add_space(6.0);
        picker::search_field(ui, &mut self.search, t("chat.forward_search"));
        ui.add_space(6.0);
        ui.separator();
        let rows = candidates(state, &self.search);
        picker::list(
            ui,
            state,
            &rows,
            &mut self.picked,
            "zalor-send-to-list",
            300.0,
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 44.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(16.0);
                if Button::primary(t("sendto.send"))
                    .enabled(!self.picked.is_empty())
                    .show(ui)
                    .clicked()
                {
                    send = true;
                }
                ui.label(
                    RichText::new(tf(
                        "newgroup.selected",
                        &[("n", &self.picked.len().to_string())],
                    ))
                    .color(p.text_secondary),
                );
            },
        );
        send
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_files_are_offered() {
        let dir = std::env::temp_dir().join(format!("zalor-sendto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        assert!(SendToDialog::new(vec![dir.join("missing"), dir.clone()]).is_none());
        let mut d = SendToDialog::new(vec![file.clone(), dir.join("missing")]).unwrap();
        assert_eq!(d.files(), std::slice::from_ref(&file));
        assert_eq!(d.summary(), "a.txt");
        // The same file twice is one; a second file is added.
        let other = dir.join("b.txt");
        std::fs::write(&other, b"y").unwrap();
        d.add_files(vec![file, other]);
        assert_eq!(d.files().len(), 2);
        assert_eq!(d.summary(), "2 files");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_share_of_text_or_files_opens_the_dialog() {
        assert!(SendToDialog::shared(Share::default()).is_none());
        let mut d = SendToDialog::shared(Share {
            files: Vec::new(),
            text: Some("hello".to_owned()),
        })
        .unwrap();
        assert_eq!(d.text(), Some("hello"));
        assert_eq!(d.summary(), "hello");
        d.add_share(Share {
            files: vec![std::env::current_exe().unwrap()],
            text: None,
        });
        assert_eq!(d.files().len(), 1);
        assert_eq!(d.text(), Some("hello"), "kept");
        assert!(
            d.summary().ends_with("\nhello"),
            "the text is shown with the files"
        );
    }
}
