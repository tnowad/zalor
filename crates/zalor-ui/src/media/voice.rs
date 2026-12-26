//! Voice messages played inside zalor: a play/pause button, a waveform that doubles as the
//! progress and seek bar, and the duration.
//!
//! The deck fetches a voice message's bytes through the model ([`zalor_model::Command::FetchMedia`],
//! like pictures), decodes them on a thread ([`zalor_audio::decode`]) and plays one at a time
//! through a [`zalor_audio::Player`]. WAV, MP3, AAC (ADTS and M4A, what Zalo sends) and Ogg Opus
//! play here. Formats without a decoder ([`DecodeError::Unsupported`]: AMR, Ogg Vorbis, HE-AAC)
//! fall back to the system's player, as before.

use crate::tokens::text;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use zalor_audio::{DecodeError, Output, Pcm, Player, decode, peaks};
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};

/// Bars in a waveform.
pub const BARS: usize = 36;

/// What the deck knows about one voice message.
#[derive(Clone, Debug)]
pub enum Entry {
    /// The bytes were asked for.
    Fetching,
    /// The bytes are on a decoder thread.
    Decoding,
    Ready {
        pcm: Arc<Pcm>,
        peaks: Vec<f32>,
    },
    /// No decoder for the format: the system's player opens it.
    Unsupported(String),
    Failed(String),
}

type Done = Arc<Mutex<Vec<(String, Result<Pcm, DecodeError>)>>>;

/// What a click on a voice message's button asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    /// Nothing more to do (playing, paused or started).
    Handled,
    /// The bytes are needed: fetch `url`.
    Fetch,
    /// The format cannot be played here: open the file with the system's player.
    OpenExternally,
}

/// The state behind every voice message in the log.
pub struct Deck {
    entries: HashMap<String, Entry>,
    /// Voice messages that start playing as soon as they are decoded.
    autoplay: Vec<String>,
    /// URLs to fetch after the frame.
    wanted: Vec<String>,
    /// URLs whose bytes were handed to a decoder (the model can drop them).
    taken: Vec<String>,
    done: Done,
    player: Player,
    /// The voice message the player holds.
    active: Option<String>,
    /// The chat whose card was last pressed: what plays in turn follows it, whichever window
    /// it is in.
    origin: Option<zalor_model::ConvId>,
    /// Called when a decode finishes (the UI wakes up).
    wake: Box<dyn Fn()>,
    /// The voice message seen playing last frame, to notice that it ended.
    was_playing: Option<String>,
    /// Who sent each voice message, as the cards painted it (for the media controls).
    senders: HashMap<String, String>,
}

impl Deck {
    pub fn new(output: Box<dyn Output>, wake: Box<dyn Fn()>) -> Self {
        Self {
            entries: HashMap::new(),
            autoplay: Vec::new(),
            wanted: Vec::new(),
            taken: Vec::new(),
            done: Done::default(),
            player: Player::new(output),
            active: None,
            origin: None,
            wake,
            was_playing: None,
            senders: HashMap::new(),
        }
    }

    /// Remembers who sent the voice message at `url` (the card calls this while painting).
    pub fn set_sender(&mut self, url: &str, sender: &str) {
        if self.senders.get(url).map(String::as_str) != Some(sender) {
            self.senders.insert(url.to_owned(), sender.to_owned());
        }
    }

    /// The message in the player, for the desktop's media controls. A message that played to
    /// its end is not offered any more.
    pub fn now_playing(&self) -> Option<NowPlaying> {
        let url = self.active.as_deref()?;
        if !self.player.is_loaded() {
            return None;
        }
        let playing = self.player.is_playing();
        if !playing && self.player.progress() <= 0.0 {
            // Stopped or finished (playback leaves the position at the start or the end).
            return None;
        }
        let length_ms = self.player.duration_ms();
        let position_ms = self.player.position_ms();
        if !playing && position_ms + 50 >= length_ms {
            return None;
        }
        Some(NowPlaying {
            kind: MediaKind::Voice,
            id: media_hub::id_of(url),
            title: crate::i18n::t("chat.voice_message").to_owned(),
            artist: self.senders.get(url).cloned().unwrap_or_default(),
            length_ms,
            position_ms,
            playing,
            can_seek: length_ms > 0,
        })
    }

    /// The audio of what [`Deck::now_playing`] offers, for another thread.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn remote(&self) -> Option<zalor_audio::Remote> {
        self.now_playing().and(self.player.remote())
    }

    /// The address of the message in the player, and the chat it was started from.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn playing_from(&self) -> Option<(&str, Option<&zalor_model::ConvId>)> {
        Some((self.active.as_deref()?, self.origin.as_ref()))
    }

    /// Pauses what plays (a call started).
    pub fn pause(&mut self) {
        // Nor does one still being fetched start by itself later.
        self.autoplay.clear();
        self.player.pause();
    }

    /// Applies a media key to the message in the player.
    pub fn control(&mut self, control: MediaControl) {
        if self.active.is_none() || !self.player.is_loaded() {
            return;
        }
        let length = self.player.duration_ms();
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "a voice message is minutes long"
        )]
        let fraction = |ms: i128| {
            if length == 0 {
                0.0
            } else {
                (ms.clamp(0, i128::from(length)) as f64 / length as f64) as f32
            }
        };
        let played = match control {
            MediaControl::Play => self.player.play(),
            MediaControl::Pause => {
                self.player.pause();
                Ok(())
            }
            MediaControl::PlayPause => self.player.toggle(),
            MediaControl::Stop => {
                self.was_playing = None;
                self.player.stop();
                Ok(())
            }
            MediaControl::SeekBy(ms) => {
                let to = i128::from(self.player.position_ms()) + i128::from(ms);
                self.player.seek(fraction(to));
                Ok(())
            }
            MediaControl::SeekTo(ms) => {
                self.player.seek(fraction(i128::from(ms)));
                Ok(())
            }
        };
        if let Err(e) = played {
            log::warn!("cannot play the voice message: {e}");
        }
    }

    pub fn entry(&self, url: &str) -> Option<&Entry> {
        self.entries.get(url)
    }

    /// Whether `url` is the message playing now.
    pub fn is_playing(&self, url: &str) -> bool {
        self.active.as_deref() == Some(url) && self.player.is_playing()
    }

    /// Playback progress of `url` (0.0..=1.0), when it is the active message.
    pub fn progress(&self, url: &str) -> Option<f32> {
        (self.active.as_deref() == Some(url)).then(|| self.player.progress())
    }

    /// The position of `url` in milliseconds, when it is the active message.
    pub fn position_ms(&self, url: &str) -> Option<u64> {
        (self.active.as_deref() == Some(url)).then(|| self.player.position_ms())
    }

    /// The play/pause button of `url` was clicked.
    pub fn click(&mut self, url: &str) -> Click {
        match self.entries.get(url) {
            None | Some(Entry::Failed(_)) => {
                self.entries.insert(url.to_owned(), Entry::Fetching);
                self.autoplay.push(url.to_owned());
                self.wanted.push(url.to_owned());
                Click::Fetch
            }
            Some(Entry::Fetching | Entry::Decoding) => Click::Handled,
            Some(Entry::Unsupported(_)) => Click::OpenExternally,
            Some(Entry::Ready { pcm, .. }) => {
                let pcm = pcm.clone();
                self.play_or_pause(url, &pcm);
                Click::Handled
            }
        }
    }

    fn play_or_pause(&mut self, url: &str, pcm: &Pcm) {
        if self.active.as_deref() != Some(url) {
            self.player.load(pcm.clone());
            self.active = Some(url.to_owned());
        }
        if let Err(e) = self.player.toggle() {
            log::warn!("cannot play the voice message: {e}");
            self.entries
                .insert(url.to_owned(), Entry::Failed(e.to_string()));
            self.active = None;
        }
        #[cfg(any(target_os = "android", test))]
        crate::voice_remote::mark_heard(url);
    }

    /// Takes up the voice message that was started while no frame was drawn.
    #[cfg(any(target_os = "android", test))]
    fn take_up(&mut self, voice: crate::voice_remote::HandBack) {
        self.entries.insert(
            voice.url.clone(),
            Entry::Ready {
                peaks: peaks(&voice.pcm, BARS),
                pcm: voice.pcm,
            },
        );
        self.player.adopt(&voice.audio);
        self.active = Some(voice.url);
        self.origin = Some(voice.conv);
        self.autoplay.clear();
    }

    /// A click on the waveform: starts `url` (or moves within it) at `fraction`.
    pub fn seek(&mut self, url: &str, fraction: f32) -> Click {
        let Some(Entry::Ready { pcm, .. }) = self.entries.get(url) else {
            return self.click(url);
        };
        let pcm = pcm.clone();
        if self.active.as_deref() != Some(url) {
            self.player.load((*pcm).clone());
            self.active = Some(url.to_owned());
        }
        self.player.seek(fraction);
        #[cfg(any(target_os = "android", test))]
        crate::voice_remote::mark_heard(url);
        if let Err(e) = self.player.play() {
            log::warn!("cannot play the voice message: {e}");
            self.entries
                .insert(url.to_owned(), Entry::Failed(e.to_string()));
        }
        Click::Handled
    }

    /// The bytes of `url` arrived: decode them on a thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn on_bytes(&mut self, url: &str, bytes: Arc<[u8]>) {
        if !matches!(self.entries.get(url), Some(Entry::Fetching)) {
            return;
        }
        self.entries.insert(url.to_owned(), Entry::Decoding);
        self.taken.push(url.to_owned());
        let (done, url) = (self.done.clone(), url.to_owned());
        let spawned = std::thread::Builder::new()
            .name("zalor-voice-decode".into())
            .spawn(move || {
                let result = decode(&bytes);
                done.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((url, result));
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the voice decoder: {e}");
        }
    }

    /// The bytes of `url` arrived: decode them inline (there are no worker threads on the web).
    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "shares the native signature; the web decodes on the UI thread"
    )]
    pub fn on_bytes(&mut self, url: &str, bytes: Arc<[u8]>) {
        if !matches!(self.entries.get(url), Some(Entry::Fetching)) {
            return;
        }
        self.entries.insert(url.to_owned(), Entry::Decoding);
        self.taken.push(url.to_owned());
        let result = decode(&bytes);
        self.done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((url.to_owned(), result));
    }

    /// The fetch of `url` failed.
    pub fn on_failed(&mut self, url: &str, reason: &str) {
        if matches!(self.entries.get(url), Some(Entry::Fetching)) {
            self.entries
                .insert(url.to_owned(), Entry::Failed(reason.to_owned()));
            self.autoplay.retain(|u| u != url);
        }
    }

    /// Lets go of decoded messages past `most`, but the one in the player.
    fn keep_decoded(&mut self, most: usize) {
        let spare: Vec<String> = self
            .entries
            .iter()
            .filter(|(url, e)| {
                matches!(e, Entry::Ready { .. }) && self.active.as_ref() != Some(*url)
            })
            .map(|(url, _)| url.clone())
            .collect();
        for url in spare.iter().take(spare.len().saturating_sub(most)) {
            self.entries.remove(url);
        }
    }

    /// Takes finished decodes in, starting the ones that were clicked. Returns whether
    /// anything changed.
    pub fn poll(&mut self) -> bool {
        let finished: Vec<_> =
            std::mem::take(&mut *self.done.lock().unwrap_or_else(PoisonError::into_inner));
        let changed = !finished.is_empty();
        for (url, result) in finished {
            match result {
                Ok(pcm) => {
                    let bars = peaks(&pcm, BARS);
                    let pcm = Arc::new(pcm);
                    self.entries.insert(
                        url.clone(),
                        Entry::Ready {
                            pcm: pcm.clone(),
                            peaks: bars,
                        },
                    );
                    if let Some(at) = self.autoplay.iter().position(|u| *u == url) {
                        self.autoplay.remove(at);
                        self.play_or_pause(&url, &pcm);
                    }
                }
                Err(DecodeError::Unsupported(format)) => {
                    self.entries
                        .insert(url.clone(), Entry::Unsupported(format.name().to_owned()));
                    self.autoplay.retain(|u| *u != url);
                }
                Err(e) => {
                    self.entries
                        .insert(url.clone(), Entry::Failed(e.to_string()));
                    self.autoplay.retain(|u| *u != url);
                }
            }
            (self.wake)();
        }
        changed
    }

    /// URLs to fetch, and URLs whose bytes the model can drop.
    pub fn drain_requests(&mut self) -> (Vec<String>, Vec<String>) {
        (
            std::mem::take(&mut self.wanted),
            std::mem::take(&mut self.taken),
        )
    }

    /// The voice message that played to its end since the last call, if one did (the player
    /// stops there and goes back to the start).
    fn take_ended(&mut self) -> Option<String> {
        let now = self.active.clone().filter(|url| self.is_playing(url));
        let before = std::mem::replace(&mut self.was_playing, now);
        before.filter(|url| {
            self.was_playing.is_none()
                && self.active.as_deref() == Some(url)
                && self.player.progress() <= 0.0
        })
    }

    /// Whether the player is running (the UI keeps repainting to move the progress).
    pub fn is_busy(&self) -> bool {
        self.player.is_playing()
            || self
                .entries
                .values()
                .any(|e| matches!(e, Entry::Fetching | Entry::Decoding))
    }
}

/// How often a playing voice message is redrawn.
const PROGRESS_REPAINT: std::time::Duration = std::time::Duration::from_millis(50);

thread_local! {
    static DECK: RefCell<Option<Deck>> = const { RefCell::new(None) };
}

/// Stops playback and drops what the deck holds of the account that is leaving.
pub(crate) fn forget() {
    DECK.with(|cell| cell.borrow_mut().take());
    #[cfg(any(target_os = "android", test))]
    crate::voice_remote::forget();
}

/// Whether this thread's deck is playing a message of `conv`.
#[cfg(any(target_os = "android", test))]
pub(crate) fn sounds(conv: &zalor_model::ConvId) -> bool {
    DECK.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|d| d.origin.as_ref() == Some(conv) && d.player.is_playing())
    })
}

/// For a surface of `conv` that may no longer be heard: pauses what this thread's deck plays of
/// it. The deck of the window is on another thread and is not touched.
pub(crate) fn pause_from(conv: &zalor_model::ConvId) {
    DECK.with(|cell| {
        if let Some(deck) = cell.borrow_mut().as_mut()
            && deck.origin.as_ref().is_none_or(|origin| origin == conv)
        {
            deck.pause();
        }
    });
}

/// Stops the message of `conv` this thread's deck plays once the chat no longer has it
/// (recalled, deleted).
pub(crate) fn stop_if_gone(state: &zalor_model::State, conv: &zalor_model::ConvId) {
    DECK.with(|cell| {
        if let Some(deck) = cell.borrow_mut().as_mut()
            && deck.origin.as_ref() == Some(conv)
            && let Some(url) = deck.active.as_deref()
            && state.messages(conv).is_some_and(|window| {
                !window.iter().any(|m| {
                    matches!(&m.body, zalor_model::MessageBody::Attachment(a)
                        if a.url.as_deref() == Some(url))
                })
            })
        {
            deck.control(MediaControl::Stop);
        }
    });
}

/// Puts a deck on this thread that plays a long silence at `url`, as started from `conv`.
#[cfg(test)]
pub(crate) fn play_silence(ctx: &egui::Context, conv: &zalor_model::ConvId, url: &str) {
    DECK.with(|cell| cell.borrow_mut().take());
    DECK.with(|cell| {
        let mut deck = Deck::new(
            Box::new(zalor_audio::FakeOutput::default()),
            Box::new(|| {}),
        );
        let pcm = Arc::new(Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.0; 600_000],
        });
        deck.entries.insert(
            url.to_owned(),
            Entry::Ready {
                peaks: Vec::new(),
                pcm: pcm.clone(),
            },
        );
        set_drawing(ctx, conv);
        deck.origin = Some(conv.clone());
        deck.play_or_pause(url, &pcm);
        assert!(deck.is_playing(url), "the fake output does not play");
        *cell.borrow_mut() = Some(deck);
    });
}

/// Whether this thread's deck is playing `url`.
#[cfg(test)]
pub(crate) fn plays(url: &str) -> bool {
    DECK.with(|cell| cell.borrow().as_ref().is_some_and(|d| d.is_playing(url)))
}

/// Runs `f` on the UI thread's deck, made on first use.
pub fn with_deck<T>(ctx: &egui::Context, f: impl FnOnce(&mut Deck) -> T) -> T {
    DECK.with(|cell| {
        let mut slot = cell.borrow_mut();
        let deck = slot.get_or_insert_with(|| {
            let ctx = ctx.clone();
            Deck::new(
                zalor_audio::default_output(),
                Box::new(move || ctx.request_repaint()),
            )
        });
        f(deck)
    })
}

fn drawing_id() -> egui::Id {
    egui::Id::unique("zalor-voice-drawing")
}

/// Says whose messages are painted from here on (each window paints its own chat).
pub fn set_drawing(ctx: &egui::Context, conv: &zalor_model::ConvId) {
    ctx.data_mut(|d| d.insert_temp(drawing_id(), conv.clone()));
}

/// The URL of the voice message after the one at `url` in the chat it was started from (else
/// the open one). A chat hidden since and no longer open does not go on by itself.
fn next_voice(
    state: &zalor_model::State,
    origin: Option<&zalor_model::ConvId>,
    url: &str,
) -> Option<String> {
    let conv = origin.or_else(|| state.active())?;
    if state.is_hidden(conv) && state.active() != Some(conv) {
        return None;
    }
    let log = state.messages(conv)?;
    let mut voices = log.iter().filter_map(|m| match &m.body {
        zalor_model::MessageBody::Attachment(a) if a.kind == zalor_model::AttachmentKind::Voice => {
            a.url.as_deref()
        }
        _ => None,
    });
    voices.find(|u| *u == url)?;
    voices.next().map(str::to_owned)
}

/// After a frame: hands the model's loaded bytes to the decoder, finished decodes to the deck,
/// and returns the fetch commands of the clicks of this frame.
pub fn after_frame(
    ctx: &egui::Context,
    state: &mut zalor_model::State,
) -> Vec<zalor_model::Command> {
    use zalor_model::Media;
    with_deck(ctx, |deck| {
        let (wanted, taken) = deck.drain_requests();
        // A second press on one that leads off Zalo follows it.
        let mut commands: Vec<_> = wanted
            .iter()
            .flat_map(|url| {
                let mut commands = state.follow_redirect(url);
                commands.extend(state.request_media(url));
                commands
            })
            .collect();
        for url in deck
            .entries
            .iter()
            .filter(|(_, e)| matches!(e, Entry::Fetching))
            .map(|(u, _)| u.clone())
            .collect::<Vec<_>>()
        {
            match state.media(&url) {
                Some(Media::Loaded(bytes)) => {
                    let bytes = bytes.clone();
                    deck.on_bytes(&url, bytes);
                }
                Some(Media::Failed) => {
                    deck.on_failed(&url, crate::i18n::t("chat.voice_download_failed"));
                }
                // Not asked for yet (a retry after a failure): ask now.
                None => commands.extend(state.request_media(&url)),
                Some(Media::Pending) => {}
            }
        }
        for url in taken {
            state.take_media(&url);
        }
        // What happened to the sound while the window drew nothing is the window's to take up,
        // not a bubble's.
        #[cfg(any(target_os = "android", test))]
        let window = !crate::host::on_surface(ctx);
        #[cfg(any(target_os = "android", test))]
        if window
            && let Some(voice) = crate::voice_remote::take_hand_back()
            && state.account().is_some_and(|a| a.user_id == voice.account)
        {
            deck.take_up(voice);
        }
        #[cfg(any(target_os = "android", test))]
        if window
            && crate::voice_remote::take_next()
            && let Some(current) = deck.active.clone()
            && let Some(next) = next_voice(state, deck.origin.as_ref(), &current)
            && !crate::media::held(ctx, &next)
        {
            deck.click(&next);
            ctx.request_repaint();
        }
        // What ended while nobody drew does not lead on to the next now.
        #[cfg(any(target_os = "android", test))]
        if window && crate::voice_remote::take_left() {
            deck.was_playing = None;
        }
        if let Some(ended) = deck.take_ended()
            && crate::chat_prefs::get(ctx).play_voices_in_sequence
            && let Some(next) = next_voice(state, deck.origin.as_ref(), &ended)
            // One kept on another site waits for its own press, and ends the sequence.
            && !crate::media::held(ctx, &next)
        {
            deck.click(&next);
            ctx.request_repaint();
        }
        deck.keep_decoded(crate::platform::budget::decoded_voices());
        if deck.poll() {
            ctx.request_repaint();
        } else if deck.is_busy() {
            // The progress of a playing clip moves slowly: no need for every frame.
            ctx.request_repaint_after(PROGRESS_REPAINT);
        }
        commands
    })
}

/// What the voice card shows next to its play button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Idle,
    /// Fetching or decoding.
    Loading,
    Playing,
}

/// The heights of the waveform bars in 0.0..=1.0: the message's peaks once decoded, else a fixed
/// placeholder pattern.
#[expect(clippy::cast_precision_loss, reason = "a few dozen bars")]
pub fn bar_levels(entry: Option<&Entry>) -> Vec<f32> {
    match entry {
        Some(Entry::Ready { peaks, .. }) if !peaks.is_empty() => peaks.clone(),
        _ => (0..BARS)
            .map(|i| 0.3 + 0.2 * ((i as f32) * 0.9).sin().abs())
            .collect(),
    }
}

/// The least distance between two bars.
const MIN_SLOT: f32 = 4.0;

/// `levels` as a waveform `width` wide draws them: fewer when they do not all fit, each the
/// loudest of those it stands for.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a width of a few hundred points"
)]
fn fit_bars(levels: &[f32], width: f32) -> Vec<f32> {
    let n = ((width / MIN_SLOT) as usize).clamp(1, levels.len().max(1));
    (0..n)
        .map(|i| {
            levels[i * levels.len() / n..(i + 1) * levels.len() / n]
                .iter()
                .fold(0.0, |a: f32, b| a.max(*b))
        })
        .collect()
}

/// The fraction of the waveform at `x` in `wave` (for seeking).
pub fn fraction_at(x: f32, wave: egui::Rect) -> f32 {
    ((x - wave.min.x) / wave.width().max(1.0)).clamp(0.0, 1.0)
}

/// The voice card's body: the play/pause button on `tile`, the waveform right of it (up to
/// `right`), the duration under it. Returns the actions of a click.
#[expect(clippy::cast_precision_loss, reason = "a few dozen bars")]
#[expect(clippy::too_many_lines, reason = "the card: button, waveform, label")]
pub fn paint(
    ui: &egui::Ui,
    rect: egui::Rect,
    tile: egui::Rect,
    right: f32,
    uid: u64,
    sender: &str,
    attachment: &zalor_model::Attachment,
) -> Vec<crate::message_log::LogAction> {
    use egui::emath::GuiRounding as _;
    use egui::{Color32, Pos2, Rect, Sense};

    use crate::message_log::LogAction;
    let Some(url) = attachment.url.as_deref() else {
        return Vec::new();
    };
    let p = crate::theme::palette(ui);
    let (entry, playing, progress, position) = with_deck(ui.ctx(), |d| {
        d.set_sender(url, sender);
        (
            d.entry(url).cloned(),
            d.is_playing(url),
            d.progress(url),
            d.position_ms(url),
        )
    });
    let mut actions = Vec::new();
    // Sent on to a site that is not Zalo's: the card names it before the press that goes there.
    let elsewhere = (!playing)
        .then(|| crate::media::moved_to(ui.ctx(), url))
        .flatten()
        .map(|host| crate::media::shown_host(Some(&host), url));
    // The bars stand a whole number of points apart, as many as fit: a narrow card draws fewer
    // of them rather than unevenly spaced ones.
    let levels = bar_levels(entry.as_ref());
    let left = (tile.max.x + 8.0).round();
    let levels = fit_bars(&levels, right - left);
    let slot = ((right - left) / levels.len() as f32).floor().max(1.0);
    let wave = Rect::from_min_max(
        Pos2::new(left, rect.min.y + 6.0),
        Pos2::new(left + slot * levels.len() as f32, rect.min.y + 30.0),
    );
    // For a finger, 44 pt around the play button and the waveform.
    let (tile_target, wave_target) = if crate::input_mode::is_touch(ui.ctx()) {
        let side = crate::tokens::size::TOUCH_TARGET;
        (
            tile.expand2(egui::vec2(((side - tile.width()) / 2.0).max(0.0), 0.0)),
            Rect::from_min_max(
                wave.min - egui::vec2(0.0, 6.0),
                wave.max + egui::vec2(0.0, 14.0),
            ),
        )
    } else {
        (tile, wave)
    };
    let button = ui
        .interact(
            tile_target,
            ui.scope_id().with(("voice-play", uid)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(match &elsewhere {
            _ if playing => crate::i18n::t("chat.voice_pause").to_owned(),
            Some(host) => crate::i18n::tf("media.load_from", &[("host", host)]),
            None => crate::i18n::t("chat.voice_play").to_owned(),
        });
    crate::components::named(&button, || {
        crate::i18n::t(if playing {
            "chat.voice_pause"
        } else {
            "chat.voice_play"
        })
        .to_owned()
    });
    let wave_response = ui
        .interact(
            wave_target,
            ui.scope_id().with(("voice-wave", uid)),
            // The play button is the keyboard's.
            Sense::CLICK,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut open = false;
    let mut clicked = |click: Click| match click {
        Click::OpenExternally => open = true,
        Click::Handled | Click::Fetch => {}
    };
    if button.clicked() || wave_response.clicked() {
        let from = ui.ctx().data(|d| d.get_temp(drawing_id()));
        with_deck(ui.ctx(), |d| d.origin = from);
    }
    if button.clicked() {
        clicked(with_deck(ui.ctx(), |d| d.click(url)));
    } else if wave_response.clicked()
        && let Some(pos) = wave_response.interact_pointer_pos()
    {
        clicked(with_deck(ui.ctx(), |d| {
            d.seek(url, fraction_at(pos.x, wave))
        }));
    }
    if open {
        actions.push(LogAction::OpenFile {
            url: url.to_owned(),
            name: attachment.name.clone(),
        });
    }
    // The bars: played ones in the accent colour.
    let played = progress.unwrap_or(0.0);
    let quiet = p.text_secondary.gamma_multiply(0.55);
    for (i, level) in levels.iter().enumerate() {
        let h = (level * wave.height()).max(3.0);
        let x = (wave.min.x + slot * (i as f32 + 0.5)).round_to_pixel_center(ui.pixels_per_point());
        let color = if (i as f32 + 0.5) / levels.len() as f32 <= played {
            p.primary
        } else {
            quiet
        };
        ui.painter().line_segment(
            [
                Pos2::new(x, wave.center().y - h / 2.0),
                Pos2::new(x, wave.center().y + h / 2.0),
            ],
            egui::Stroke::new((slot * 0.6).floor().clamp(2.0, 3.0), color),
        );
    }
    // The duration, or position / duration while it is the message in the player.
    let total = u64::from(attachment.duration_ms);
    let label = match (&entry, position) {
        (Some(Entry::Unsupported(format)), _) => {
            crate::i18n::tf("chat.voice_unsupported", &[("format", format)])
        }
        (Some(Entry::Failed(reason)), _) => reason.clone(),
        (_, Some(pos)) => format!(
            "{} / {}",
            zalor_model::format_duration(u32::try_from(pos / 1000).unwrap_or(0)),
            zalor_model::format_duration(u32::try_from(total / 1000).unwrap_or(0)),
        ),
        _ => zalor_model::format_duration(u32::try_from(total / 1000).unwrap_or(0)),
    };
    let font = crate::theme::regular(text::CAPTION);
    let galley = match &elsewhere {
        Some(host) => crate::media::host_label(
            ui.painter(),
            "media.load_from",
            host,
            &font,
            p.text_secondary,
            right - wave.min.x,
            1,
        ),
        None => ui.painter().layout_no_wrap(label, font, p.text_secondary),
    };
    ui.painter().galley(
        Pos2::new(wave.min.x, rect.max.y - 4.0 - galley.size().y),
        galley,
        Color32::PLACEHOLDER,
    );
    actions
}

/// What the play button shows.
pub fn look(ui: &egui::Ui, url: &str) -> Look {
    with_deck(ui.ctx(), |d| {
        if d.is_playing(url) {
            Look::Playing
        } else if matches!(d.entry(url), Some(Entry::Fetching | Entry::Decoding)) {
            Look::Loading
        } else {
            Look::Idle
        }
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use zalor_audio::FakeOutput;

    use super::*;

    #[test]
    fn a_narrow_waveform_draws_fewer_bars() {
        let levels = bar_levels(None);
        assert_eq!(fit_bars(&levels, 300.0), levels);
        assert_eq!(fit_bars(&levels, 81.0).len(), 20);
        assert_eq!(fit_bars(&[0.1, 0.9, 0.2, 0.3], 8.0), [0.9, 0.3]);
    }

    fn wav(frames: usize) -> Arc<[u8]> {
        let samples: Vec<i16> = (0..frames)
            .map(|i| i16::try_from(i % 1000).unwrap())
            .collect();
        let data_len = u32::try_from(samples.len() * 2).unwrap();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1000u32.to_le_bytes());
        b.extend_from_slice(&2000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b.into()
    }

    fn deck() -> (Deck, FakeOutput) {
        let out = FakeOutput::default();
        (Deck::new(Box::new(out.clone()), Box::new(|| {})), out)
    }

    fn settle(deck: &mut Deck) {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            deck.poll();
            if !matches!(deck.entries.values().next(), Some(Entry::Decoding)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the decoder did not finish");
    }

    #[test]
    fn a_message_that_arrives_after_a_pause_does_not_play_by_itself() {
        let (mut d, _out) = deck();
        assert_eq!(d.click("u"), Click::Fetch);
        // A call connects.
        d.pause();
        d.on_bytes("u", wav(1000));
        settle(&mut d);
        assert!(matches!(d.entries.get("u"), Some(Entry::Ready { .. })));
        assert!(!d.player.is_playing());
    }

    #[test]
    fn click_fetches_then_decodes_then_plays_and_pauses() {
        let (mut d, out) = deck();
        assert_eq!(d.click("u"), Click::Fetch);
        assert_eq!(
            d.click("u"),
            Click::Handled,
            "a second click while fetching"
        );
        let (wanted, _) = d.drain_requests();
        assert_eq!(wanted, ["u"]);
        d.on_bytes("u", wav(2000));
        settle(&mut d);
        // The click that asked for it starts it.
        assert!(d.is_playing("u"));
        assert!(matches!(d.entry("u"), Some(Entry::Ready { peaks, .. }) if peaks.len() == BARS));
        let heard = out.pull(100, 1000, 1);
        assert!(heard.iter().any(|s| s.abs() > 0.0));
        assert_eq!(d.click("u"), Click::Handled);
        assert!(!d.is_playing("u"));
        d.click("u");
        assert!(d.is_playing("u"));
        let (_, taken) = d.drain_requests();
        assert_eq!(taken, ["u"]);
    }

    #[test]
    fn a_message_that_ends_is_reported_once_and_a_paused_one_is_not() {
        let (mut d, out) = deck();
        d.click("u");
        d.on_bytes("u", wav(2000));
        settle(&mut d);
        assert_eq!(d.take_ended(), None);
        out.pull(100, 1000, 1);
        d.click("u");
        assert_eq!(d.take_ended(), None, "paused");
        d.click("u");
        assert_eq!(d.take_ended(), None);
        out.pull(3000, 1000, 1);
        assert_eq!(d.take_ended().as_deref(), Some("u"));
        assert_eq!(d.take_ended(), None);
    }

    #[test]
    fn seeking_starts_and_moves_playback() {
        let (mut d, out) = deck();
        d.click("u");
        d.on_bytes("u", wav(2000));
        settle(&mut d);
        d.click("u");
        assert!(!d.is_playing("u"));
        d.seek("u", 0.5);
        assert!(d.is_playing("u"));
        assert_eq!(d.position_ms("u"), Some(1000));
        assert!((d.progress("u").unwrap() - 0.5).abs() < 0.01);
        assert!(out.is_open());
    }

    #[test]
    fn only_one_message_plays_at_a_time() {
        let (mut d, _out) = deck();
        for url in ["a", "b"] {
            d.click(url);
            d.on_bytes(url, wav(2000));
        }
        let end = Instant::now() + Duration::from_secs(5);
        while d.entries.values().any(|e| matches!(e, Entry::Decoding)) && Instant::now() < end {
            d.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        d.poll();
        let playing: Vec<&str> = ["a", "b"].into_iter().filter(|u| d.is_playing(u)).collect();
        assert_eq!(playing.len(), 1, "{playing:?}");
        let other = if playing[0] == "a" { "b" } else { "a" };
        d.click(other);
        assert!(d.is_playing(other));
        assert!(!d.is_playing(playing[0]));
    }

    #[test]
    fn unsupported_formats_go_to_the_system_player() {
        let (mut d, _out) = deck();
        assert_eq!(d.click("aac"), Click::Fetch);
        d.on_bytes("aac", b"#!AMR\n\x04".to_vec().into());
        settle(&mut d);
        assert!(matches!(d.entry("aac"), Some(Entry::Unsupported(f)) if f == "AMR"));
        assert_eq!(d.click("aac"), Click::OpenExternally);
        assert!(!d.is_playing("aac"));
    }

    #[test]
    fn aac_voice_messages_play_in_the_app() {
        let (mut d, out) = deck();
        for (key, bytes) in [
            (
                "adts",
                &include_bytes!("../../../zalor-audio/tests/fixtures/tone.aac")[..],
            ),
            (
                "m4a",
                &include_bytes!("../../../zalor-audio/tests/fixtures/tone.m4a")[..],
            ),
        ] {
            assert_eq!(d.click(key), Click::Fetch);
            d.on_bytes(key, bytes.to_vec().into());
            let end = Instant::now() + Duration::from_secs(5);
            while matches!(d.entry(key), Some(Entry::Decoding)) && Instant::now() < end {
                d.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
            d.poll();
            assert!(matches!(d.entry(key), Some(Entry::Ready { .. })), "{key}");
            // The click that asked for the bytes starts it once they are decoded.
            assert!(d.is_playing(key));
            let heard = out.pull(1600, 16_000, 1);
            assert!(heard.iter().any(|s| s.abs() > 0.01), "{key} is silent");
        }
    }

    /// A voice message sent on to another site says which before the press that goes there.
    #[test]
    fn a_moved_message_names_the_site_before_the_second_press() {
        use zalor_model::{Account, ClientEvent, State, UserId};
        let url = "https://voice.zadn.vn/a.m4a";
        let ctx = egui::Context::default();
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(state.request_media(url).is_some());
        state.apply(ClientEvent::MediaMoved {
            url: url.into(),
            host: "other.test".into(),
        });
        state.apply(ClientEvent::MediaFailed {
            url: url.into(),
            reason: String::new(),
        });
        crate::media::set_hold_foreign(&ctx, true);
        crate::media::after_frame(&ctx, &mut state);
        let attachment = zalor_model::Attachment {
            kind: zalor_model::AttachmentKind::Voice,
            url: Some(url.to_owned()),
            ..zalor_model::Attachment::default()
        };
        let mut drawn = String::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(260.0, 56.0));
            let tile = egui::Rect::from_min_size(rect.min, egui::vec2(40.0, 40.0));
            paint(ui, rect, tile, rect.max.x, 1, "You", &attachment);
        });
        for clipped in &out.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                drawn.push_str(text.galley.text());
            }
        }
        out.textures_delta.clear();
        assert!(drawn.contains("other.test"), "{drawn:?}");
    }

    #[test]
    fn failed_downloads_can_be_retried() {
        let (mut d, _out) = deck();
        d.click("u");
        d.on_failed("u", "HTTP 404");
        assert!(matches!(d.entry("u"), Some(Entry::Failed(_))));
        assert_eq!(d.click("u"), Click::Fetch);
    }

    #[test]
    fn a_missing_sound_card_marks_the_message_failed() {
        let mut d = Deck::new(Box::new(FakeOutput::failing()), Box::new(|| {}));
        d.click("u");
        d.on_bytes("u", wav(100));
        settle(&mut d);
        assert!(matches!(d.entry("u"), Some(Entry::Failed(_))));
        assert!(!d.is_playing("u"));
    }

    #[test]
    fn what_plays_next_follows_the_chat_it_was_started_from() {
        use zalor_model::{ClientEvent, ConvId, IncomingMessage, MessageBody, MsgId};
        let mut state = zalor_model::State::new();
        state.apply(ClientEvent::LoggedIn(zalor_model::Account {
            user_id: zalor_model::UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        for (n, (conv, url)) in [("a", "a1"), ("a", "a2"), ("b", "b1"), ("b", "b2")]
            .into_iter()
            .enumerate()
        {
            state.apply(ClientEvent::MessageReceived {
                conv: ConvId::new(conv),
                message: IncomingMessage {
                    server_id: MsgId::new(url),
                    local_id: None,
                    sender: zalor_model::UserId::new("bob"),
                    ts: zalor_model::Timestamp(1_700_000_000_000 + i64::try_from(n).unwrap()),
                    body: MessageBody::Attachment(zalor_model::Attachment {
                        kind: zalor_model::AttachmentKind::Voice,
                        url: Some(url.into()),
                        ..zalor_model::Attachment::default()
                    }),
                    reactions: zalor_model::Reactions::default(),
                },
            });
        }
        let commands = state.open_conversation(&ConvId::new("a"));
        drop(commands);
        let next = |state: &zalor_model::State, from: Option<&str>, url: &str| {
            next_voice(state, from.map(ConvId::new).as_ref(), url)
        };
        assert_eq!(next(&state, Some("b"), "b1").as_deref(), Some("b2"));
        assert_eq!(next(&state, None, "a1").as_deref(), Some("a2"));
        state.apply(ClientEvent::List(zalor_model::ListEvent::HiddenSet(vec![
            ConvId::new("b"),
        ])));
        assert_eq!(next(&state, Some("b"), "b1"), None);
    }
}
