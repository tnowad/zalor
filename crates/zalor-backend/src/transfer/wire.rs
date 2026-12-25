//! The messages of a move. The receiving side asks, the sending side answers, so going on after a
//! lost connection is only asking from where it stopped.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::channel::{Alive, Broken, Channel};

pub(super) const VERSION: u32 = 1;
/// The most one request asks for.
pub(super) const WINDOW: u64 = 1024 * 1024;
/// The item number of the manifest.
pub(super) const MANIFEST: u32 = u32::MAX;

const CONTROL: u8 = 0;
const DATA: u8 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Ask {
    Hello {
        version: u32,
        uid: String,
        /// The commitment to the value [`Ask::Reveal`] shows, as hex.
        commit: String,
    },
    Reveal {
        value: String,
    },
    Get {
        item: u32,
        offset: u64,
        len: u64,
    },
    Done,
    Cancel,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Refusal {
    Version,
    Account,
    Busy,
    No,
    Cancelled,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Reply {
    /// The sending side's value, once it has the commitment.
    Value {
        value: String,
    },
    /// The user has not answered yet.
    Wait,
    Welcome {
        manifest: u64,
        /// The pre-shared key from now on, as hex: the code's secret is then worth nothing.
        resume: String,
    },
    Refused(Refusal),
}

pub(super) enum Answer {
    Reply(Reply),
    Data(Vec<u8>),
}

fn control(value: &impl Serialize) -> Result<Vec<u8>, Broken> {
    let mut out = vec![CONTROL];
    serde_json::to_writer(&mut out, value).map_err(|_| Broken::Bad)?;
    Ok(out)
}

pub(super) fn ask(channel: &mut Channel, ask: &Ask) -> Result<(), Broken> {
    channel.send(&control(ask)?)
}

pub(super) fn reply(channel: &mut Channel, reply: &Reply) -> Result<(), Broken> {
    channel.send(&control(reply)?)
}

pub(super) fn data(channel: &mut Channel, bytes: &[u8]) -> Result<(), Broken> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    out.push(DATA);
    out.extend_from_slice(bytes);
    channel.send(&out)
}

pub(super) fn read_ask(
    channel: &mut Channel,
    wait: Duration,
    alive: Alive<'_>,
) -> Result<Ask, Broken> {
    match channel.receive(wait, alive)?.split_first() {
        Some((&CONTROL, json)) => serde_json::from_slice(json).map_err(|_| Broken::Bad),
        _ => Err(Broken::Bad),
    }
}

pub(super) fn read_answer(
    channel: &mut Channel,
    wait: Duration,
    alive: Alive<'_>,
) -> Result<Answer, Broken> {
    let mut message = channel.receive(wait, alive)?;
    match message.first() {
        Some(&CONTROL) => serde_json::from_slice(&message[1..])
            .map(Answer::Reply)
            .map_err(|_| Broken::Bad),
        Some(&DATA) => {
            message.remove(0);
            Ok(Answer::Data(message))
        }
        _ => Err(Broken::Bad),
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .filter_map(|digit| char::from_digit(digit.into(), 16))
        .collect()
}

pub(super) fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
