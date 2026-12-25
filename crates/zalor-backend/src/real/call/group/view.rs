//! Which members' pictures a group call takes (those on screen), and what it does on a weak
//! link: the sound goes on, our video stops and only the speaker's picture is asked for.

use std::collections::HashSet;

use zalor_model::CallFigures;

use super::{AudioIo, CallDriver, CallUpdate, ClientEvent, GroupState, Instant, VideoSource};

/// Pictures decoded at most before the screen has said which it shows.
pub(super) const MAX_DECODERS: usize = 16;

impl GroupState {
    /// Whether `uid`'s picture is to be decoded.
    pub(super) fn decodes(&self, uid: u32) -> bool {
        match &self.view {
            Some(view) => view.iter().any(|v| v.0 == uid),
            None => self.downlinks.contains_key(&uid) || self.downlinks.len() < MAX_DECODERS,
        }
    }

    /// The share of sound lost over the last second, and the longest delay added. Taken from
    /// the lower middle of the members, so that one person's bad link is not taken for ours
    /// (with a single other member the two cannot be told apart).
    fn reading(&mut self) -> Option<(f32, u32)> {
        let audio = self.audio.as_ref()?;
        let mut lost = Vec::new();
        let mut delay = 0;
        let mut seen = std::mem::take(&mut self.counted);
        for (&uid, r) in &audio.members {
            let s = r.stats();
            let now = (s.played, s.fec + s.concealed);
            let before = seen.remove(&uid).unwrap_or(now);
            self.counted.insert(uid, now);
            let gone = now.1.saturating_sub(before.1);
            let all = gone + now.0.saturating_sub(before.0);
            delay = delay.max(r.target_ms());
            if all >= 20 {
                #[expect(clippy::cast_precision_loss, reason = "a second of frames")]
                lost.push(gone as f32 / all as f32);
            }
        }
        lost.sort_by(f32::total_cmp);
        let middle = lost.get(lost.len().saturating_sub(1) / 2)?;
        Some((*middle, delay))
    }
}

impl<A: AudioIo> CallDriver<A> {
    /// The screen shows these members, the speaker first, each so many pixels wide.
    pub(in crate::real::call) fn group_view(&mut self, view: &[(u32, u32)], now: Instant) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        let view = view[..view.len().min(64)].to_vec();
        let shown: HashSet<u32> = view.iter().map(|v| v.0).collect();
        let before: HashSet<u32> = g.view.iter().flatten().map(|v| v.0).collect();
        // Pictures no longer on screen: their decoders go.
        let gone: Vec<u32> = g
            .downlinks
            .keys()
            .copied()
            .filter(|uid| !shown.contains(uid))
            .collect();
        for uid in &gone {
            g.downlinks.remove(uid);
            self.feed.clear(VideoSource::Member(*uid));
        }
        if let Some(s) = &mut g.session {
            s.set_view(&view, now);
            // Newly on screen: a fresh picture to start from.
            for &uid in shown.difference(&before) {
                s.request_key_frame(uid, now);
            }
        }
        g.view = Some(view);
    }

    /// Once a second: judges the link, and says the numbers.
    pub(super) fn group_judge(&mut self, now: Instant) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        let Some((lost, delay)) = g.reading() else {
            return;
        };
        let call_id = g.call_id;
        let change = g.weak.sample(lost, now);
        if let (Some(weak), Some(s)) = (change, &mut g.session) {
            s.set_weak(weak, now);
        }
        if let Some(on) = change {
            self.hold_video(on);
        }
        if let Some(on) = change {
            self.emit(ClientEvent::CallUpdate(CallUpdate::VideoHeld {
                call_id,
                on,
            }));
        }
        let video = self
            .video
            .as_ref()
            .filter(|v| v.uplink.is_some() && !v.held)
            .map(|v| {
                let s = v.sender;
                (s.width, s.height, s.fps, s.bitrate_bps / 1000)
            });
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a share of 1"
        )]
        let figures = CallFigures {
            lost_percent: (lost * 100.0).round() as u8,
            delay_ms: u16::try_from(delay).unwrap_or(u16::MAX),
            video,
        };
        self.emit(ClientEvent::CallUpdate(CallUpdate::Figures {
            call_id,
            figures,
        }));
    }
}
