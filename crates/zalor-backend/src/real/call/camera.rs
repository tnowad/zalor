//! The camera and screen of a 1-1 call.

use super::{
    AudioIo, CallDriver, CallProblem, CallUpdate, ClientEvent, Downlink, Duration, EncodedFrame,
    GroupShare, Instant, ScreenSource, SenderConfig, Uplink, Value, Video, VideoSource, mpsc,
    plan_from_zrtc_config, screen_config,
};

impl<A: AudioIo> CallDriver<A> {
    /// Our camera on or off in a video call: tell the peer (12006, or the group broadcast) and
    /// open or close it.
    pub(super) fn set_camera(&mut self, on: bool) {
        let video = self.current.as_ref().is_some_and(|c| c.video)
            || self.group_state.as_ref().is_some_and(|g| g.video);
        if !video {
            log::debug!("call: camera {on} outside a video call");
            return;
        }
        log::info!("call video: camera {}", if on { "on" } else { "off" });
        self.camera_on = on;
        let held = self.video.as_ref().is_some_and(|v| v.held);
        self.tell_camera(on && !held);
        if self.screen_on_camera() {
            // The screen keeps the stream; the camera comes back when sharing stops.
            return;
        }
        // A camera that runs next to a shared screen (own share peer) leaves the preview to it.
        let preview = self.sharing.is_none();
        let Some(v) = &mut self.video else { return };
        if !on {
            v.uplink = None;
        } else if v.uplink.is_none() {
            v.uplink = Some(Uplink::start_with(
                self.camera_io.as_mut(),
                v.sender,
                self.feed.clone(),
                v.frames_tx.clone(),
                self.video_errors_tx.clone(),
                preview,
            ));
        }
    }

    /// The running camera stopped: it is turned off, for the peer too, and the user is told.
    pub(super) fn lose_camera(&mut self) {
        if !self.camera_on {
            return;
        }
        if self.testing_camera {
            // The check in Settings: say that it failed.
            self.problem(CallProblem::DeviceFailed, false);
            return;
        }
        self.set_camera(false);
        let group = self.group_state.as_ref().map(|g| g.call_id);
        let one = self.current.as_ref().and_then(|c| c.call_id);
        if let Some(call_id) = one.or(group) {
            self.emit(ClientEvent::CallUpdate(CallUpdate::CameraLost { call_id }));
        }
    }

    /// Tells the others whether our picture comes (12006, or the group's state broadcast).
    pub(super) fn tell_camera(&mut self, on: bool) {
        if self.group.is_active() {
            self.group.set_camera(on);
        } else {
            self.engine.set_camera(on);
        }
    }

    /// The network only carries the sound now, or both again. The others are told as when the
    /// camera is switched off, so that they do not look at a still picture.
    pub(super) fn hold_video(&mut self, on: bool) {
        let Some(v) = &mut self.video else { return };
        v.held = on;
        if !on && let Some(u) = &v.uplink {
            u.request_key();
        }
        if self.camera_on && !self.screen_on_camera() {
            self.tell_camera(!on);
        }
    }

    /// A video call rings (either way): open the camera for the preview. Its frames are dropped
    /// until the media starts. Closed again on decline or when the call ends.
    pub(super) fn start_preview(&mut self) {
        if self.video.is_some() || !self.camera_on {
            return;
        }
        log::info!("call video: camera preview while ringing");
        self.ensure_video(SenderConfig::default());
    }

    /// The preview of a call that rings here: somebody else's doing, so a camera that would ask
    /// the user for access waits for the answer ([`Self::start_video`]).
    pub(super) fn start_ring_preview(&mut self) {
        if !self.camera_io.asks_first() {
            self.start_preview();
        }
    }

    /// The camera's picture for the check in the settings, outside any call. A call that began
    /// meanwhile keeps the camera only if it is a video call.
    pub(super) fn test_camera(&mut self, on: bool) {
        if on {
            if self.current.is_none() && !self.group.is_active() && self.video.is_none() {
                self.testing_camera = true;
                self.camera_on = true;
                self.start_preview();
            }
        } else if std::mem::take(&mut self.testing_camera)
            && !self.group.is_active()
            && !self.current.as_ref().is_some_and(|c| c.video)
        {
            self.stop_video();
        }
    }

    /// A call started while the settings' check held the camera (the window may not draw
    /// again to say the check is over): the check ends, and only a video call keeps the camera.
    pub(super) fn end_test_for_call(&mut self) {
        if !self.testing_camera || (self.current.is_none() && !self.group.is_active()) {
            return;
        }
        self.testing_camera = false;
        let video = self.current.as_ref().is_some_and(|c| c.video)
            || self.group_state.as_ref().is_some_and(|g| g.video);
        if !video {
            self.camera_on = false;
            self.stop_video();
        }
    }

    /// The video state with our camera (when on) encoding at `sender`, without a decoder.
    pub(super) fn ensure_video(&mut self, sender: SenderConfig) {
        let on_camera = self.screen_on_camera();
        if let Some(v) = &mut self.video {
            if v.sender != sender {
                v.sender = sender;
                if !on_camera && let Some(u) = &v.uplink {
                    u.set_config(sender);
                }
            }
            return;
        }
        let (frames_tx, frames_rx) = mpsc::unbounded_channel();
        let (screen_tx, screen_rx) = mpsc::unbounded_channel();
        let (_want_key_tx, want_key_rx) = mpsc::unbounded_channel();
        let preview = self.sharing.is_none();
        let uplink = self.camera_on.then(|| {
            Uplink::start_with(
                self.camera_io.as_mut(),
                sender,
                self.feed.clone(),
                frames_tx.clone(),
                self.video_errors_tx.clone(),
                preview,
            )
        });
        self.video = Some(Video {
            downlink: None,
            uplink,
            frames_tx,
            frames_rx,
            screen: None,
            screen_tx,
            screen_rx,
            want_key_rx,
            sender,
            sent_frames: 0,
            held: false,
            stats_at: Instant::now(),
        });
    }

    /// The shared screen rides on our camera stream: always in 1-1 calls, in a group call only
    /// when 12044 gave no share peer.
    pub(super) fn screen_on_camera(&self) -> bool {
        self.sharing.is_some()
            && match &self.group_state {
                Some(g) if self.group.is_active() => matches!(g.share, GroupShare::OnCamera),
                _ => true,
            }
    }

    /// Camera, screen, decoders and preview off.
    pub(super) fn stop_video(&mut self) {
        if self.video.take().is_some() {
            log::info!("call video: stopped");
        }
        self.sharing = None;
        self.feed.clear_all();
    }

    /// Video starts for a video call: the decode thread and, with the camera on, the camera
    /// (already open when it was previewed while ringing).
    pub(super) fn start_video(&mut self) {
        if !self.current.as_ref().is_some_and(|c| c.video) {
            return;
        }
        if self.video.as_ref().is_some_and(|v| v.downlink.is_some()) {
            return;
        }
        let plan = self
            .video_plan
            .clone()
            .unwrap_or_else(|| plan_from_zrtc_config(&Value::Null));
        let sender = SenderConfig::from_plan(&plan);
        self.ensure_video(sender);
        let Some(v) = &mut self.video else { return };
        let (want_key_tx, want_key_rx) = mpsc::unbounded_channel();
        v.want_key_rx = want_key_rx;
        v.downlink = match Downlink::start(self.feed.clone(), want_key_tx) {
            Ok(d) => Some(d),
            Err(e) => {
                log::warn!("call video: cannot start the decode thread: {e}");
                None
            }
        };
        log::info!(
            "call video: started (ladder {:?}, camera {})",
            plan.ladder
                .iter()
                .map(|r| format!("{}:{}x{}@{}/{}k", r.id, r.width, r.height, r.fps, r.kbps))
                .collect::<Vec<_>>(),
            if self.camera_on { "on" } else { "off" }
        );
    }

    /// Shares `source` in place of the camera, or goes back to the camera. 1-1 calls tell the
    /// peer with 12064; group calls go through [`Self::group_share_screen`].
    pub(super) fn share_screen(&mut self, source: Option<ScreenSource>) {
        if self.group.is_active() && self.group_state.as_ref().is_some_and(|g| g.connected) {
            self.group_share_screen(source);
            return;
        }
        let one = self
            .current
            .as_ref()
            .filter(|c| c.connected && c.video)
            .and_then(|c| c.call_id);
        let Some(call_id) = one else {
            log::info!("call: screen sharing needs a connected video call");
            if let Some(id) = self.current.as_ref().and_then(|c| c.call_id) {
                self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
                    call_id: id,
                    on: false,
                }));
            }
            return;
        };
        let on = source.is_some();
        if self.sharing.is_none() && !on {
            return;
        }
        if !self.engine.set_sharing(on) {
            return;
        }
        log::info!(
            "call video: screen share {}",
            source.as_ref().map_or("off", ScreenSource::label)
        );
        self.sharing.clone_from(&source);
        let camera_cfg = self
            .video
            .as_ref()
            .map_or_else(SenderConfig::default, |v| v.sender);
        self.ensure_video(camera_cfg);
        let camera_on = self.camera_on;
        let Some(v) = &mut self.video else { return };
        v.uplink = None;
        self.feed.clear(VideoSource::Local);
        v.uplink = match source {
            Some(source) => Some(Uplink::start_screen(
                (self.screen_io)(source).as_mut(),
                screen_config(None),
                self.feed.clone(),
                v.frames_tx.clone(),
                self.video_errors_tx.clone(),
                self.desk.share_paused,
            )),
            None if camera_on => Some(Uplink::start(
                self.camera_io.as_mut(),
                v.sender,
                self.feed.clone(),
                v.frames_tx.clone(),
                self.video_errors_tx.clone(),
            )),
            None => None,
        };
        self.blank_share();
        self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing { call_id, on }));
    }

    /// One encoded frame of our camera to the relay.
    pub(super) fn send_video(&mut self, frame: &EncodedFrame, now: Instant) {
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            if s.is_started() {
                s.send_video_frame(&frame.data, frame.key, now);
            }
            return;
        }
        // The network only carries the sound now.
        if self.video.as_ref().is_some_and(|v| v.held) {
            return;
        }
        let Some(m) = &mut self.media else { return };
        if !m.relay.is_started() {
            return;
        }
        match m.relay.send_video_frame(&frame.data, frame.key, now) {
            Ok(0) => {}
            Ok(_) => {
                if let Some(v) = &mut self.video {
                    v.sent_frames += 1;
                    if v.sent_frames == 1 {
                        log::info!(
                            "call video: first frame sent ({}x{}, {} bytes, key {})",
                            frame.width,
                            frame.height,
                            frame.data.len(),
                            frame.key
                        );
                    }
                    if now.saturating_duration_since(v.stats_at) >= Duration::from_secs(5) {
                        v.stats_at = now;
                        let s = m.relay.stats();
                        let r = m.relay.rtcp_counters();
                        log::info!(
                            "call video relay: tx {} pkts ({} resent), rx {} pkts ({} bad, {} PT 100), peer key requests {}; rtcp sent twcc {} reports {} nack {} pli {}",
                            s.video_tx,
                            s.retransmits,
                            s.video_rx,
                            s.video_rx_bad,
                            s.video_rx_fec,
                            s.key_requests,
                            r.twcc,
                            r.reports,
                            r.nack,
                            r.pli
                        );
                    }
                }
            }
            Err(e) => log::debug!("call video: frame not sent: {e}"),
        }
    }
}
