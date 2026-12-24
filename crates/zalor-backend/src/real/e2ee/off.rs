//! Turning end-to-end encryption off with a contact whose device cannot take encrypted
//! messages: the question after a 550 (`E2EE_DOWNGRADE`) and the 580 it sends.

use std::sync::{Arc, PoisonError};

use zalo_e2ee::protocol::{self, cmd};
use zalor_model::{ClientEvent, ConvId};

use super::{Live, ThreadKind, Transport, conv, map, registered};

/// Asks the user about `peer`, once per run.
pub(super) fn offer<T: Transport + 'static>(live: &Live<T>, peer: &str) {
    if !live.e2ee.is_peer(peer) {
        return;
    }
    let new = live
        .e2ee
        .offered
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(peer.to_owned());
    if new {
        live.emit(ClientEvent::E2eeDowngradeOffer { conv: conv(peer) });
    }
}

/// The user accepted: tells the server and both sides' devices (580), then forgets the peer.
pub(in crate::real) fn command<T: Transport + 'static>(live: Arc<Live<T>>, chat: ConvId) {
    tokio::spawn(async move {
        let Some((ThreadKind::User, peer)) = map::parse_conv(&chat) else {
            return;
        };
        let (Some(rt), true) = (live.e2ee.realtime(), registered(&live)) else {
            return failed(&live);
        };
        let body = {
            let store = live.e2ee.store();
            let devices: Vec<u32> = store
                .peers
                .get(peer)
                .map(|p| p.devices.keys().copied().collect())
                .unwrap_or_default();
            let id = store.local.as_ref().map_or(0, |l| l.registration_id);
            protocol::disable_e2ee_body(peer, &store.my_devices, id, &devices)
        };
        if let Err(e) = rt.request(cmd::DISABLE_E2EE, 0, body).await {
            log::info!("e2ee: turning encryption off failed: {e}");
            return failed(&live);
        }
        super::disable_peer(&live, peer, true);
    });
}

fn failed<T: Transport + 'static>(live: &Live<T>) {
    live.emit(ClientEvent::Error {
        message: "Could not turn end-to-end encryption off. Try again.".into(),
    });
}
