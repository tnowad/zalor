//! GIF-tab intents on [`State`] (`crate::gif`): the lists the panel shows and sending one.

use super::State;
use crate::domain::{Attachment, AttachmentKind, MessageBody};
use crate::event::Command;
use crate::gif::{GifCommand, GifItem, Gifs};
use crate::ids::{ConvId, Timestamp};

impl State {
    /// The GIF tab's lists.
    pub fn gifs(&self) -> &Gifs {
        &self.gifs
    }

    /// The first page of trending GIFs, asked for once (the tab is open).
    pub fn request_gif_trending(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.request_trending().map(Command::Gif)
    }

    /// The next page of trending GIFs (the grid scrolled to its end).
    pub fn more_gif_trending(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.more_trending().map(Command::Gif)
    }

    /// The search box now holds `text`: shows its results (a text under two characters shows
    /// trending again).
    pub fn search_gifs(&mut self, text: &str) -> Option<Command> {
        self.account()?;
        self.gifs.search_for(text).map(Command::Gif)
    }

    /// The next page of the search results.
    pub fn more_gif_results(&mut self) -> Option<Command> {
        self.account()?;
        self.gifs.more_search().map(Command::Gif)
    }

    /// The GIF tab was opened: lists that failed may be asked for again.
    pub fn gif_tab_opened(&mut self) {
        self.gifs.reopened();
    }

    /// Sends `gif` (shown right away as a pending GIF message). PC `_sendGif`.
    pub fn send_gif(&mut self, conv: &ConvId, gif: GifItem, now: Timestamp) -> Option<Command> {
        let body = MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Gif {
                width: gif.width,
                height: gif.height,
            },
            url: Some(gif.original_url.clone()).filter(|u| !u.is_empty()),
            thumb_url: Some(gif.normal_url.clone()).filter(|u| !u.is_empty()),
            ..Attachment::default()
        });
        let local_id = self.insert_pending(conv, body, now)?;
        self.gifs.remember_sent(local_id, gif.clone());
        Some(Command::Gif(GifCommand::Send {
            conv: conv.clone(),
            local_id,
            gif,
        }))
    }
}
