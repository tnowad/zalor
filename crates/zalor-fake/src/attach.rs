//! Attachments in the demo backend: uploads tick through progress and are acked; nothing leaves
//! the machine. A file named with "fail" fails.

use std::sync::Arc;
use std::time::Duration;

use zalor_model::{AttachCommand, AttachEvent, Bank, ClientEvent, ConvId, LocalId, OutgoingItem};

use crate::fake::{Shared, now};
use crate::rt::{sleep, spawn};

pub(super) fn command(shared: &Arc<Shared>, command: AttachCommand) {
    match command {
        AttachCommand::SendPhotos { conv, items, .. }
        | AttachCommand::SendVideos { conv, items, .. }
        | AttachCommand::SendFiles { conv, items } => {
            spawn(uploads(shared.clone(), conv, items));
        }
        AttachCommand::SendVoice { conv, item, .. } => {
            spawn(uploads(shared.clone(), conv, vec![item]));
        }
        AttachCommand::SendContactCard { conv, local_id, .. }
        | AttachCommand::SendBankCard { conv, local_id, .. } => {
            let shared = shared.clone();
            spawn(async move {
                sleep(shared.script.ack_after).await;
                ack(&shared, conv, local_id);
            });
        }
        AttachCommand::Cancel { local_id } => {
            log::info!("fake: cancel {local_id} (the demo uploads finish anyway)");
        }
        AttachCommand::LoadBanks => shared.emit(ClientEvent::Attach(AttachEvent::BanksLoaded(
            [
                ("970436", "Vietcombank"),
                ("970415", "VietinBank"),
                ("970418", "BIDV"),
                ("970407", "Techcombank"),
                ("970422", "MB"),
            ]
            .into_iter()
            .map(|(bin, name)| Bank {
                bin: bin.into(),
                short_name: name.into(),
                name: name.into(),
                logo_url: None,
            })
            .collect(),
        ))),
    }
}

async fn uploads(shared: Arc<Shared>, conv: ConvId, items: Vec<OutgoingItem>) {
    for item in items {
        let total = item.size.max(1);
        for step in 1..=4u64 {
            sleep(Duration::from_millis(150)).await;
            shared.emit(ClientEvent::Attach(AttachEvent::Progress {
                conv: conv.clone(),
                local_id: item.local_id,
                sent: total * step / 4,
                total,
            }));
        }
        if item.source.name().to_lowercase().contains("fail") {
            shared.emit(ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id: item.local_id,
                reason: "simulated failure".into(),
            });
        } else {
            ack(&shared, conv.clone(), item.local_id);
        }
    }
}

fn ack(shared: &Shared, conv: ConvId, local_id: LocalId) {
    let server_id = shared.server_id(&conv);
    shared.emit(ClientEvent::SendAcked {
        conv,
        local_id,
        server_id,
        ts: now(),
    });
}
