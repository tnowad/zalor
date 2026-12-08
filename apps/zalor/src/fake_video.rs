//! The desktop video side of a simulated call: our test-pattern "camera" (encoded too, as in a
//! real call, then dropped) and the peer's video through the real H.264 path (`crate::video`).
//!
//! This is the desktop half of the `zalor_fake::CallVideo` hook: the fake backend's simulated
//! call state machine calls back into here to turn our camera on and off. The web build has no
//! video stack and simply leaves the hook unset, so its calls are audio-only.

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use zalor_fake::CallVideo;

/// The pictures of a simulated video call.
struct FakeVideo {
    peer: Option<crate::video::FakePeerVideo>,
    ours: Option<crate::video::Uplink>,
    /// Our encoded frames (nobody to send them to).
    drain: Option<JoinHandle<()>>,
}

impl FakeVideo {
    fn start(feed: &zalor_model::VideoFeed, camera: bool) -> Self {
        let peer = match crate::video::FakePeerVideo::start(feed) {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!("fake call: no peer video: {e}");
                None
            }
        };
        let mut v = Self {
            peer,
            ours: None,
            drain: None,
        };
        v.camera(feed, camera);
        v
    }

    fn camera(&mut self, feed: &zalor_model::VideoFeed, on: bool) {
        if !on {
            self.ours = None;
            if let Some(d) = self.drain.take() {
                d.abort();
            }
            return;
        }
        if self.ours.is_some() {
            return;
        }
        let (frames_tx, mut frames_rx) = mpsc::unbounded_channel();
        let (errors_tx, _errors_rx) = mpsc::unbounded_channel();
        self.ours = Some(crate::video::Uplink::start(
            &mut crate::video::PatternCamera {
                width: 640,
                height: 360,
                fps: 15,
                tint: 0,
            },
            zalo_call_media::video::pipeline::SenderConfig::default(),
            feed.clone(),
            frames_tx,
            errors_tx,
        ));
        self.drain = Some(tokio::spawn(async move {
            while frames_rx.recv().await.is_some() {}
        }));
    }
}

impl Drop for FakeVideo {
    fn drop(&mut self) {
        self.ours = None;
        self.peer = None;
        if let Some(d) = self.drain.take() {
            d.abort();
        }
    }
}

impl CallVideo for FakeVideo {
    fn set_camera(&mut self, feed: &zalor_model::VideoFeed, on: bool) {
        self.camera(feed, on);
    }
}

/// The [`zalor_fake::CallVideoFactory`] for the desktop: every simulated video call gets a
/// [`FakeVideo`].
pub fn fake_call_video_factory() -> zalor_fake::CallVideoFactory {
    Box::new(
        |feed: &zalor_model::VideoFeed, camera: bool| -> Box<dyn CallVideo> {
            Box::new(FakeVideo::start(feed, camera))
        },
    )
}
