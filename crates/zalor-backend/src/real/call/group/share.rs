//! Screen sharing in a group call.

use super::{
    AudioIo, CallDriver, CallUpdate, ClientEvent, EncodedFrame, GroupShare, GroupState, Instant,
    ScreenSource, SenderConfig, Uplink, bind_udp, random_u32, screen_config, wall_ms,
};

impl<A: AudioIo> CallDriver<A> {
    /// A datagram of the share peer's socket.
    pub(in crate::real::call) fn group_share_datagram(
        &mut self,
        from: std::net::SocketAddr,
        buf: &[u8],
        now: Instant,
    ) {
        if let Some(GroupShare::Peer(p)) = self.group_state.as_mut().map(|g| &mut g.share) {
            p.handle_datagram(from, buf, now);
        }
    }

    // ---- screen sharing -----------------------------------------------------------------

    /// Shares `source` in a connected group call, or stops (`None`). Starting sends 12044; our
    /// screen is previewed at once, but goes out only when the share peer is up (a peer of its
    /// own, `shareScreenId` of the answer) or, if 12044 gave none, on the camera stream.
    pub(in crate::real::call) fn group_share_screen(&mut self, source: Option<ScreenSource>) {
        let Some(call_id) = self.group_state.as_ref().map(|g| g.call_id) else {
            return;
        };
        let on = source.is_some();
        if self.sharing.is_none() && !on {
            return;
        }
        log::info!(
            "call video: screen share {} (group)",
            source.as_ref().map_or("off", ScreenSource::label)
        );
        let Some(source) = source else {
            self.group_share_stop();
            self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
                call_id,
                on: false,
            }));
            return;
        };
        if self.sharing.is_none() {
            if !self.group.set_sharing(true) {
                log::info!("call: screen sharing needs a connected group call");
                self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
                    call_id,
                    on: false,
                }));
                return;
            }
            if let Some(g) = &mut self.group_state {
                g.share = GroupShare::Requesting;
            }
            // The camera keeps going on its own stream; the screen takes the preview.
            if let Some(u) = self.video.as_ref().and_then(|v| v.uplink.as_ref()) {
                u.set_preview(false);
            }
        }
        self.sharing = Some(source.clone());
        let camera_cfg = self
            .video
            .as_ref()
            .map_or_else(SenderConfig::default, |v| v.sender);
        self.ensure_video(camera_cfg);
        let kbps = self.group_state.as_ref().and_then(GroupState::share_kbps);
        let Some(v) = &mut self.video else { return };
        v.screen = Some(Uplink::start_screen(
            (self.screen_io)(source).as_mut(),
            screen_config(kbps),
            self.feed.clone(),
            v.screen_tx.clone(),
            self.video_errors_tx.clone(),
            self.desk.share_paused,
        ));
        self.blank_share();
        self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
            call_id,
            on: true,
        }));
    }

    /// Sharing off: 12044 status 0, the share peer closed, the camera back as it was.
    pub(super) fn group_share_stop(&mut self) {
        self.sharing = None;
        // The engine stops the share (12044 status 0) or notes the pending answer is moot.
        self.group.set_sharing(false);
        let mode = self.group_state.as_mut().map_or(GroupShare::Off, |g| {
            std::mem::replace(&mut g.share, GroupShare::Off)
        });
        let on_camera = matches!(mode, GroupShare::OnCamera);
        self.group_share_end_peer(mode);
        let camera_on = self.camera_on;
        if on_camera && let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.set_camera(camera_on);
        }
        let Some(v) = &mut self.video else { return };
        v.screen = None;
        if on_camera {
            // The camera was paused for the screen.
            if camera_on && v.uplink.is_none() {
                v.uplink = Some(Uplink::start(
                    self.camera_io.as_mut(),
                    v.sender,
                    self.feed.clone(),
                    v.frames_tx.clone(),
                    self.video_errors_tx.clone(),
                ));
            }
        } else if let Some(u) = &v.uplink {
            u.set_preview(true);
        }
    }

    /// Stops a share peer (`EndCall`) and closes its socket.
    pub(super) fn group_share_end_peer(&mut self, mode: GroupShare) {
        let socket = self
            .group_state
            .as_mut()
            .and_then(|g| g.share_socket.take());
        if let GroupShare::Peer(mut s) = mode {
            s.stop();
            while let Some(t) = s.poll_transmit() {
                if let Some(socket) = &socket {
                    let _ = socket.try_send_to(&t.data, t.to);
                }
            }
            log::info!(
                "call: screen share peer stopped: {} video packets",
                s.stats().video_tx
            );
        }
    }

    /// 12044's answer named `share_screen_id`: open the share peer on the SFU we joined.
    pub(super) fn group_share_open(&mut self, share_screen_id: u32, now: Instant) {
        if self.sharing.is_none() {
            return;
        }
        let seq = random_u32() as u16;
        let peer = self
            .group_state
            .as_ref()
            .and_then(|g| g.session.as_ref())
            .and_then(|s| s.open_share(share_screen_id, seq));
        let Some(mut peer) = peer else {
            log::warn!("call: cannot set up the screen share peer");
            self.group_share_fallback();
            return;
        };
        let socket = match bind_udp() {
            Ok(s) => s,
            Err(e) => {
                log::warn!("call: cannot open a UDP socket for the screen share: {e}");
                self.group_share_fallback();
                return;
            }
        };
        log::info!(
            "call: screen share peer {share_screen_id} on SFU {}",
            peer.server().rtp_addr
        );
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit in 52 bits
        peer.set_wall_clock(now, wall_ms() as f64);
        peer.prepare(now);
        if let Some(g) = &mut self.group_state {
            g.share = GroupShare::Peer(peer);
            g.share_socket = Some(socket);
        }
    }

    /// The engine closes the share peer (only when it stops the share itself).
    pub(super) fn group_share_close(&mut self) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        if matches!(g.share, GroupShare::Peer(_)) {
            let mode = std::mem::replace(&mut g.share, GroupShare::Off);
            self.group_share_end_peer(mode);
        }
    }

    /// No share peer to be had: the screen replaces our camera on our own stream (what zalor
    /// did before it opened share peers). Ends a share peer that was opened, and tells the
    /// server the share is over.
    pub(super) fn group_share_fallback(&mut self) {
        if self.sharing.is_none() {
            return;
        }
        let mode = match &mut self.group_state {
            Some(g) if !matches!(g.share, GroupShare::Off | GroupShare::OnCamera) => {
                std::mem::replace(&mut g.share, GroupShare::OnCamera)
            }
            _ => return,
        };
        self.group_share_end_peer(mode);
        // 12044 status 0 when the server had named a peer; the share goes on the camera stream.
        self.group.set_sharing(false);
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.set_camera(true);
        }
        if let Some(v) = &mut self.video {
            v.uplink = None;
        }
        self.screen_key();
    }

    /// The next frame of the screen is a key frame.
    pub(super) fn screen_key(&self) {
        if let Some(u) = self.video.as_ref().and_then(|v| v.screen.as_ref()) {
            u.request_key();
        }
    }

    /// One encoded frame of the shared screen: to the share peer, or (fallback) the camera stream.
    pub(in crate::real::call) fn group_send_screen(&mut self, frame: &EncodedFrame, now: Instant) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        match &mut g.share {
            GroupShare::Peer(s) => {
                s.send_video_frame(&frame.data, frame.key, now);
            }
            GroupShare::OnCamera => {
                if let Some(s) = g.session.as_mut().filter(|s| s.is_started()) {
                    s.send_video_frame(&frame.data, frame.key, now);
                }
            }
            GroupShare::Off | GroupShare::Requesting => {}
        }
    }
}
