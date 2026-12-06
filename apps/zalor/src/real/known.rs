//! The messages the backend has handed to the model, kept by server id.
//!
//! Reacting to a message and pinning it need more than the model keeps: the `cliMsgId` of
//! someone else's message, the wire `msgType`, the sender's name and the content. The model
//! stays free of wire details, so the backend remembers the last [`CAPACITY`] messages it saw
//! (history, realtime, synced) and looks them up by `(conversation, msgId)`.

use std::collections::{HashMap, VecDeque};

use zalo_client::api::GroupMsg;
use zalor_model::ConvId;

/// Messages kept. A full history page is 50; this covers many open conversations.
pub const CAPACITY: usize = 20_000;

#[derive(Default)]
pub struct KnownMessages {
    by_id: HashMap<(ConvId, String), GroupMsg>,
    order: VecDeque<(ConvId, String)>,
}

impl KnownMessages {
    /// Remembers `m` (by its `msgId`) as a message of `conv`. Messages without an id are
    /// skipped; a known id is replaced.
    pub fn insert(&mut self, conv: &ConvId, m: &GroupMsg) {
        let id = m.msg_id.to_string();
        if id.is_empty() || id == "0" {
            return;
        }
        let key = (conv.clone(), id);
        if self.by_id.insert(key.clone(), m.clone()).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > CAPACITY {
            if let Some(old) = self.order.pop_front() {
                self.by_id.remove(&old);
            }
        }
    }

    pub fn get(&self, conv: &ConvId, msg_id: &str) -> Option<&GroupMsg> {
        self.by_id.get(&(conv.clone(), msg_id.to_owned()))
    }

    /// The `msgId` this device knows for a message of `conv` that another device names by
    /// `global` (its `msgId` here, or the `realMsgId` an E2EE copy carries) or by its
    /// `cliMsgId` (`client`). `None` when nothing matches.
    pub fn local_id(&self, conv: &ConvId, global: &str, client: Option<&str>) -> Option<String> {
        if self.get(conv, global).is_some() {
            return Some(global.to_owned());
        }
        let in_conv = || self.by_id.iter().filter(|((c, _), _)| c == conv);
        in_conv()
            .find(|(_, m)| m.real_msg_id.as_str() == global)
            .or_else(|| {
                let client = client.filter(|c| !c.is_empty() && *c != "0")?;
                in_conv().find(|(_, m)| m.cli_msg_id.as_str() == client)
            })
            .map(|((_, id), _)| id.clone())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str) -> GroupMsg {
        GroupMsg {
            msg_id: id.into(),
            ..GroupMsg::default()
        }
    }

    #[test]
    fn keeps_the_newest_and_skips_unacked() {
        let mut k = KnownMessages::default();
        let c = ConvId::new("g:1");
        k.insert(&c, &msg("0"));
        assert_eq!(k.len(), 0);
        for i in 1..=CAPACITY + 5 {
            k.insert(&c, &msg(&i.to_string()));
        }
        assert_eq!(k.len(), CAPACITY);
        assert!(k.get(&c, "1").is_none());
        assert!(k.get(&c, &(CAPACITY + 5).to_string()).is_some());
        assert!(k.get(&ConvId::new("u:1"), "10").is_none());
    }

    #[test]
    fn another_devices_ids_find_this_devices_copy() {
        let mut k = KnownMessages::default();
        let conv = ConvId::new("u:5");
        k.insert(
            &conv,
            &GroupMsg {
                msg_id: "901".into(),
                real_msg_id: "900".into(),
                cli_msg_id: "7".into(),
                ..GroupMsg::default()
            },
        );
        assert_eq!(k.local_id(&conv, "901", None).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "900", None).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "1", Some("7")).as_deref(), Some("901"));
        assert_eq!(k.local_id(&conv, "1", Some("8")), None);
        assert_eq!(k.local_id(&ConvId::new("u:6"), "900", None), None);
    }
}
