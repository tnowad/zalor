//! `zalor tail`: connect the realtime websocket with the stored session and
//! print one line per event (or the raw events as JSON lines with `--json`).
//!
//! Names come from `getminiprofiles` (users) and `getmg-v2` (groups), cached
//! for the run ([`Names`]); the sender's `dName` on group messages fills the
//! cache for free. Connecting takes over the realtime connection of any Zalo
//! Web/PC session of the account (one per account); when another one takes it
//! back, the server sends cmd 3000 and tail stops.

use std::time::Duration;

use anyhow::{Context as _, bail};
use chrono::{Local, TimeZone as _};
use clap::Args;
use serde_json::{Value, json};
use zalo_client::api::{GroupMsg, from_value_lenient};
use zalo_client::compose::{Names, fetch_names, is_self};
use zalo_client::realtime::config_with_file_queues;
use zalo_realtime::{
    ChatMessage, ControlEvent, ControlKind, DisconnectReason, RealtimeClient, RealtimeEvent,
    Sync2Control, TerminalReason, ThreadKind,
};

use crate::chat::Ctx;

/// What `zalor tail` prints when another session took the connection.
pub const TAKEN_OVER: &str = "another Zalo Web/PC session took over";

#[derive(Args)]
pub struct TailArgs {
    /// Print every event as one JSON object per line (`{"event": .., ...raw}`)
    #[arg(long)]
    pub json: bool,
}

pub async fn run(ctx: &Ctx, args: &TailArgs) -> anyhow::Result<()> {
    let mut cfg = config_with_file_queues(&ctx.session, &ctx.device, None)
        .context("building the realtime connection from the stored session")?;
    cfg.session_check = Some(ctx.session_check()?);
    eprintln!(
        "Connecting to Zalo realtime as uid {}. This takes over the realtime connection of an \
         open Zalo Web/PC session of this account. Ctrl-C to stop.",
        ctx.uid
    );
    let mut client = RealtimeClient::connect(cfg).context("starting the realtime client")?;
    let handle = client.handle();
    let mut names = Names::new();
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    loop {
        let event = tokio::select! {
            r = &mut ctrl_c => {
                r.context("listening for Ctrl-C")?;
                eprintln!("Stopping...");
                handle.shutdown();
                // Wait briefly for the close to go out.
                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                    while let Some(ev) = client.recv().await {
                        if matches!(ev, RealtimeEvent::Terminated(_)) {
                            break;
                        }
                    }
                })
                .await;
                return Ok(());
            }
            ev = client.recv() => ev,
        };
        let Some(event) = event else {
            return Ok(());
        };
        // Printing is not saving: the queue cursors stay where the app left them.
        if matches!(event, RealtimeEvent::Checkpoint(_)) {
            continue;
        }
        if args.json {
            println!("{}", event_json(&event));
        } else {
            resolve_names(ctx, &mut names, &event).await;
            if let Some(line) = format_event(&event, &names, &ctx.uid, &local_time) {
                println!("{line}");
            }
        }
        if let RealtimeEvent::Terminated(reason) = &event {
            return match reason {
                TerminalReason::Shutdown => Ok(()),
                TerminalReason::SessionExpired => Err(crate::exit::SessionExpired.into()),
                other => bail!("realtime stopped: {}", terminal_text(other)),
            };
        }
    }
}

/// Fills `names` with what `event` needs, asking the server once per id.
async fn resolve_names(ctx: &Ctx, names: &mut Names, event: &RealtimeEvent) {
    if let RealtimeEvent::Message(m) = event
        && let Some(n) = m.display_name.as_deref()
        && !is_self(&m.uid_from, &ctx.uid)
    {
        names.insert_user(&m.uid_from, n);
    }
    let (users, groups) = wanted_ids(event);
    let (users, groups) = names.take_missing(users, groups);
    if users.is_empty() && groups.is_empty() {
        return;
    }
    match fetch_names(&ctx.client, &ctx.codec, &users, &groups).await {
        Ok(found) => names.insert_fetched(&found),
        Err(e) => eprintln!("warning: could not look up names: {e}"),
    }
}

/// The user and group ids `event` mentions.
pub fn wanted_ids(event: &RealtimeEvent) -> (Vec<&str>, Vec<&str>) {
    let mut ids: (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let mut threads: Vec<(ThreadKind, Option<&str>)> = Vec::new();
    match event {
        RealtimeEvent::Message(m) => {
            threads.push((m.thread, Some(&m.thread_id)));
            threads.push((ThreadKind::User, Some(&m.uid_from)));
        }
        RealtimeEvent::Undo(u) => {
            threads.push((u.thread, Some(&u.thread_id)));
            threads.push((ThreadKind::User, Some(&u.uid_from)));
        }
        RealtimeEvent::Delivered(d) => threads.push((d.thread, d.thread_id.as_deref())),
        RealtimeEvent::Seen(s) => threads.push((s.thread, s.thread_id.as_deref())),
        RealtimeEvent::ClearUnread(c) => threads.push((c.thread, c.thread_id.as_deref())),
        RealtimeEvent::Reaction(r) => {
            threads.push((r.thread, Some(&r.thread_id)));
            threads.push((ThreadKind::User, Some(&r.uid_from)));
        }
        RealtimeEvent::Typing(t) => {
            threads.push((t.thread, Some(&t.thread_id)));
            threads.push((ThreadKind::User, Some(&t.uid)));
        }
        _ => {}
    }
    for (kind, id) in threads {
        match (kind, id) {
            (_, None) => {}
            (ThreadKind::User, Some(id)) => ids.0.push(id),
            (ThreadKind::Group, Some(id)) => ids.1.push(id),
        }
    }
    ids
}

/// `HH:MM:SS` in local time (now when `ms` is `None`).
fn local_time(ms: Option<i64>) -> String {
    let t = ms
        .and_then(|m| Local.timestamp_millis_opt(m).single())
        .unwrap_or_else(Local::now);
    t.format("%H:%M:%S").to_string()
}

fn terminal_text(reason: &TerminalReason) -> String {
    match reason {
        TerminalReason::SessionTakenOver => TAKEN_OVER.to_owned(),
        TerminalReason::ServerClosed { code, reason } if reason.is_empty() => {
            format!("the server closed the connection (code {code})")
        }
        TerminalReason::ServerClosed { code, reason } => {
            format!("the server closed the connection (code {code}: {reason})")
        }
        TerminalReason::RetriesExhausted { last } => {
            format!("gave up reconnecting ({})", disconnect_text(last))
        }
        TerminalReason::Shutdown => "stopped".to_owned(),
        other => format!("{other:?}"),
    }
}

fn disconnect_text(reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::Connect(e) => format!("connect failed: {e}"),
        DisconnectReason::HttpStatus(s) => format!("handshake refused with HTTP {s}"),
        DisconnectReason::EstablishTimeout => "no handshake in time".to_owned(),
        DisconnectReason::Handshake(e) => format!("bad handshake: {e}"),
        DisconnectReason::PingTimeout => "no pong in time".to_owned(),
        DisconnectReason::StalePong => "no pong for too long (after a suspend?)".to_owned(),
        DisconnectReason::Backlog => "this terminal is too far behind".to_owned(),
        DisconnectReason::Requested => "reconnect requested".to_owned(),
        DisconnectReason::Closed { code, reason } => match code {
            Some(c) if reason.is_empty() => format!("closed by the server (code {c})"),
            Some(c) => format!("closed by the server (code {c}: {reason})"),
            None => "closed by the server".to_owned(),
        },
        DisconnectReason::Eof => "the connection ended".to_owned(),
        DisconnectReason::Io(e) => format!("i/o error: {e}"),
        other => format!("{other:?}"),
    }
}

/// `#group` or `@user`, by name when known.
fn conv_label(names: &Names, kind: ThreadKind, id: &str) -> String {
    match kind {
        ThreadKind::Group => format!("#{}", names.group(id).unwrap_or(id)),
        ThreadKind::User => format!("@{}", names.user(id).unwrap_or(id)),
    }
}

fn conv_label_opt(names: &Names, kind: ThreadKind, id: Option<&str>) -> String {
    conv_label(names, kind, id.unwrap_or("?"))
}

fn sender_label<'a>(names: &'a Names, uid: &'a str, self_uid: &str) -> &'a str {
    if is_self(uid, self_uid) {
        "me"
    } else {
        names.user(uid).unwrap_or(uid)
    }
}

/// The text of a message, or `[msgType] title` for other content.
pub fn message_text(m: &ChatMessage) -> String {
    if let Some(t) = m.text() {
        return t.to_owned();
    }
    from_value_lenient::<GroupMsg>(m.raw.clone())
        .map_or_else(|_| format!("[{}]", m.msg_type), |g| g.preview())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn control_text(c: &ControlEvent) -> String {
    match &c.kind {
        ControlKind::TransferSync2(Sync2Control::Status(s)) => format!(
            "sync2: transfer {} status {}",
            s.sync_id,
            s.status.map_or_else(|| "?".to_owned(), |v| v.to_string())
        ),
        ControlKind::TransferSync2(Sync2Control::UploadBatch(b)) => format!(
            "sync2: batch {} of {}{}{}",
            b.idx.map_or_else(|| "?".to_owned(), |v| v.to_string()),
            b.sync_id,
            if b.is_last { " (last)" } else { "" },
            if b.err == 0 {
                String::new()
            } else {
                format!(" err {}", b.err)
            }
        ),
        ControlKind::TransferSync2(Sync2Control::Error(b)) => {
            format!("sync2: transfer {} failed (err {})", b.sync_id, b.err)
        }
        ControlKind::TransferMsg(_) => "control: transfer_msg (temp key)".to_owned(),
        ControlKind::UserDevices(_) => "control: user devices changed".to_owned(),
        _ => format!("control: {}/{}", c.act_type, c.act),
    }
}

/// One line for `event`, or `None` for events not worth a line (queue
/// containers). `time` formats a millisecond timestamp (`None`: now).
pub fn format_event(
    event: &RealtimeEvent,
    names: &Names,
    self_uid: &str,
    time: &dyn Fn(Option<i64>) -> String,
) -> Option<String> {
    let now = || time(None);
    Some(match event {
        RealtimeEvent::Connecting { url, attempt } => {
            format!("{}  -- connecting to {url} (attempt {attempt})", now())
        }
        RealtimeEvent::Connected { .. } => format!("{}  -- connected", now()),
        RealtimeEvent::Disconnected {
            reason, retry_in, ..
        } => format!(
            "{}  -- disconnected: {}; retrying in {}s",
            now(),
            disconnect_text(reason),
            retry_in.as_secs()
        ),
        RealtimeEvent::Terminated(reason) => {
            format!("{}  -- {}", now(), terminal_text(reason))
        }
        RealtimeEvent::Batch(_) => return None,
        RealtimeEvent::Message(_)
        | RealtimeEvent::Undo(_)
        | RealtimeEvent::Delivered(_)
        | RealtimeEvent::Seen(_)
        | RealtimeEvent::ClearUnread(_)
        | RealtimeEvent::Reaction(_)
        | RealtimeEvent::Typing(_) => return chat_line(event, names, self_uid, time),
        other => other_line(other, time),
    })
}

/// Messages, receipts, read marks, reactions and typing.
fn chat_line(
    event: &RealtimeEvent,
    names: &Names,
    self_uid: &str,
    time: &dyn Fn(Option<i64>) -> String,
) -> Option<String> {
    let now = || time(None);
    Some(match event {
        RealtimeEvent::Message(m) => format!(
            "{}  {}  {}: {}",
            time(m.ts),
            conv_label(names, m.thread, &m.thread_id),
            sender_label(names, &m.uid_from, self_uid),
            one_line(&message_text(m))
        ),
        RealtimeEvent::Undo(u) => format!(
            "{}  {}  {} recalled message {}",
            time(u.ts),
            conv_label(names, u.thread, &u.thread_id),
            sender_label(names, &u.uid_from, self_uid),
            u.target_msg_id.as_deref().unwrap_or("?")
        ),
        RealtimeEvent::Delivered(d) => format!(
            "{}  {}  receipt: msg {} delivered to {}, seen by {}",
            time(d.m_sts),
            conv_label_opt(names, d.thread, d.thread_id.as_deref()),
            d.msg_id.as_deref().unwrap_or("?"),
            d.delivered_uids.len(),
            d.seen_uids.len()
        ),
        RealtimeEvent::Seen(s) => format!(
            "{}  {}  seen: msg {}",
            now(),
            conv_label_opt(names, s.thread, s.thread_id.as_deref()),
            s.msg_id.as_deref().unwrap_or("?")
        ),
        RealtimeEvent::ClearUnread(c) => format!(
            "{}  {}  read up to msg {} (on another device)",
            time(c.ts),
            conv_label_opt(names, c.thread, c.thread_id.as_deref()),
            c.last_msg_id.as_deref().unwrap_or("?")
        ),
        RealtimeEvent::Reaction(r) => format!(
            "{}  {}  {} {} msg {}",
            time(r.ts),
            conv_label(names, r.thread, &r.thread_id),
            sender_label(names, &r.uid_from, self_uid),
            if r.icon.is_empty() {
                "removed a reaction from".to_owned()
            } else {
                format!("reacted {} to", r.icon)
            },
            r.targets
                .iter()
                .find_map(|t| t.global_msg_id.as_deref())
                .or(r.msg_id.as_deref())
                .unwrap_or("?")
        ),
        RealtimeEvent::Typing(t) => format!(
            "{}  {}  {} is typing",
            time(t.ts),
            conv_label(names, t.thread, &t.thread_id),
            sender_label(names, &t.uid, self_uid)
        ),
        _ => return None,
    })
}

/// Controls, protocol items and anything unknown.
fn other_line(event: &RealtimeEvent, time: &dyn Fn(Option<i64>) -> String) -> String {
    let now = || time(None);
    match event {
        RealtimeEvent::Control(c) => format!("{}  {}", time(c.ts), control_text(c)),
        RealtimeEvent::Action(c) => format!("{}  action: {}/{}", time(c.ts), c.act_type, c.act),
        RealtimeEvent::E2eeSession(e) => format!(
            "{}  e2ee: session item from {}",
            now(),
            e.uid_from.as_deref().unwrap_or("?")
        ),
        RealtimeEvent::InteractiveFile(f) => format!(
            "{}  interactive file action in {}",
            time(f.created_action_time),
            f.thread_id.as_deref().unwrap_or("?")
        ),
        RealtimeEvent::CloudNeedVerify(_) => format!("{}  cloud: verification needed", now()),
        RealtimeEvent::Unknown { cmd, sub_cmd, json } => {
            let mut s = json.to_string();
            if s.len() > 120 {
                let cut = (0..=120)
                    .rev()
                    .find(|i| s.is_char_boundary(*i))
                    .unwrap_or(0);
                s.truncate(cut);
                s.push('…');
            }
            format!("{}  cmd {cmd}/{sub_cmd}: {s}", now())
        }
        RealtimeEvent::FrameError {
            cmd,
            sub_cmd,
            error,
        } => format!(
            "{}  frame error (cmd {}/{}): {error}",
            now(),
            cmd.map_or_else(|| "?".to_owned(), |c| c.to_string()),
            sub_cmd.map_or_else(|| "?".to_owned(), |c| c.to_string())
        ),
        other => format!("{}  {other:?}", now()),
    }
}

/// `{"event": name, ...}` with the item's raw JSON for `--json`.
pub fn event_json(event: &RealtimeEvent) -> Value {
    let thread = |k: ThreadKind| match k {
        ThreadKind::User => "user",
        ThreadKind::Group => "group",
    };
    match event {
        RealtimeEvent::Connecting { url, attempt } => {
            json!({"event": "connecting", "url": url, "attempt": attempt})
        }
        RealtimeEvent::Connected { url, auth } => {
            json!({"event": "connected", "url": url, "auth": auth})
        }
        RealtimeEvent::Disconnected {
            reason, retry_in, ..
        } => json!({
            "event": "disconnected",
            "reason": disconnect_text(reason),
            "retryInMs": u64::try_from(retry_in.as_millis()).unwrap_or(u64::MAX),
        }),
        RealtimeEvent::Terminated(r) => json!({"event": "terminated", "reason": terminal_text(r)}),
        RealtimeEvent::Batch(b) => {
            json!({"event": "batch", "cmd": b.cmd, "subCmd": b.sub_cmd, "raw": b.raw})
        }
        RealtimeEvent::Message(m) => {
            json!({"event": "message", "thread": thread(m.thread), "threadId": m.thread_id, "raw": m.raw})
        }
        RealtimeEvent::Undo(u) => {
            json!({"event": "undo", "thread": thread(u.thread), "raw": u.raw})
        }
        RealtimeEvent::Delivered(d) => {
            json!({"event": "delivered", "thread": thread(d.thread), "raw": d.raw})
        }
        RealtimeEvent::Seen(s) => {
            json!({"event": "seen", "thread": thread(s.thread), "raw": s.raw})
        }
        RealtimeEvent::ClearUnread(c) => {
            json!({"event": "clearUnread", "thread": thread(c.thread), "raw": c.raw})
        }
        RealtimeEvent::E2eeSession(e) => json!({"event": "e2eeSession", "raw": e.raw}),
        RealtimeEvent::Control(c) => json!({"event": "control", "raw": c.raw}),
        RealtimeEvent::Typing(t) => {
            json!({"event": "typing", "thread": thread(t.thread), "raw": t.raw})
        }
        RealtimeEvent::Action(c) => json!({"event": "action", "raw": c.raw}),
        RealtimeEvent::Reaction(r) => {
            json!({"event": "reaction", "thread": thread(r.thread), "raw": r.raw})
        }
        RealtimeEvent::InteractiveFile(f) => json!({"event": "interactiveFile", "raw": f.raw}),
        RealtimeEvent::CloudNeedVerify(c) => json!({"event": "cloudNeedVerify", "raw": c.raw}),
        RealtimeEvent::Unknown { cmd, sub_cmd, json } => {
            json!({"event": "unknown", "cmd": cmd, "subCmd": sub_cmd, "raw": json})
        }
        RealtimeEvent::FrameError {
            cmd,
            sub_cmd,
            error,
        } => json!({"event": "frameError", "cmd": cmd, "subCmd": sub_cmd, "error": error}),
        other => json!({"event": "other", "debug": format!("{other:?}")}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalo_client::compose::FetchedNames;
    use zalo_realtime::classify;

    fn names() -> Names {
        let mut n = Names::new();
        n.insert_fetched(&FetchedNames {
            users: [("u1".to_owned(), "Lan".to_owned())].into(),
            groups: [("g1".to_owned(), "Nhóm".to_owned())].into(),
            ..FetchedNames::default()
        });
        n
    }

    fn time(ms: Option<i64>) -> String {
        ms.map_or_else(|| "now".to_owned(), |m| format!("t{m}"))
    }

    fn line(cmd: u16, data: Value) -> Vec<String> {
        classify(cmd, 0, data)
            .iter()
            .filter_map(|e| format_event(e, &names(), "me", &time))
            .collect()
    }

    #[test]
    fn group_messages_with_names() {
        let lines = line(
            521,
            json!({"lastActionId": "1", "groupMsgs": [
                {"msgId": "10", "cliMsgId": "1", "uidFrom": "u1", "idTo": "g1", "msgType": "webchat",
                 "content": "xin chào\nbạn", "ts": "1000"},
                {"msgId": "11", "cliMsgId": "2", "uidFrom": "0", "idTo": "g1", "msgType": "webchat",
                 "content": "ok", "ts": "1001"},
                {"msgId": "12", "cliMsgId": "3", "uidFrom": "u2", "idTo": "g2", "msgType": "chat.photo",
                 "content": {"title": "ảnh"}, "ts": "1002"},
            ]}),
        );
        assert_eq!(
            lines,
            [
                "t1000  #Nhóm  Lan: xin chào bạn",
                "t1001  #Nhóm  me: ok",
                "t1002  #g2  u2: [chat.photo] ảnh",
            ]
        );
    }

    #[test]
    fn one_to_one_message_uses_the_peer() {
        let lines = line(
            501,
            json!({"msgs": [{"msgId": "5", "uidFrom": "u1", "idTo": "0", "msgType": "webchat",
                "content": "hi", "ts": "7"}]}),
        );
        assert_eq!(lines, ["t7  @Lan  Lan: hi"]);
    }

    #[test]
    fn receipts_and_clear_unread_are_compact() {
        let lines = line(
            522,
            json!({"delivereds": [{"msgId": "11", "seen": 0, "deliveredUids": ["u1", "u2"],
                "seenUids": [], "groupId": "g1", "mSTs": 2000}]}),
        );
        assert_eq!(
            lines,
            ["t2000  #Nhóm  receipt: msg 11 delivered to 2, seen by 0"]
        );
        let lines = line(
            504,
            json!({"clearUnreads": [{"idTo": "g1", "lastMsgId": "11", "isGroup": 1, "ts": "3000"}]}),
        );
        assert_eq!(
            lines,
            ["t3000  #Nhóm  read up to msg 11 (on another device)"]
        );
    }

    #[test]
    fn sync2_controls_and_unknowns() {
        let control = |act_type: &str, act: &str, data: Value| {
            json!({"controls": [{"actionId": "1", "controlId": "2",
                "content": {"act_type": act_type, "act": act, "data": data.to_string(), "ts": 9}}]})
        };
        let lines = line(
            601,
            control(
                "transfer_sync2",
                "upload_batch",
                json!({"syncId": "S", "idx": 3, "isLast": 1, "err": 0}),
            ),
        );
        assert_eq!(lines, ["t9  sync2: batch 3 of S (last)"]);
        let lines = line(
            601,
            control(
                "transfer_sync2",
                "transfer_status",
                json!({"syncId": "S", "status": 2}),
            ),
        );
        assert_eq!(lines, ["t9  sync2: transfer S status 2"]);
        let lines = line(601, control("group", "join", json!({})));
        assert_eq!(lines, ["t9  control: group/join"]);
        assert_eq!(line(9999, json!({"a": 1})), ["now  cmd 9999/0: {\"a\":1}"]);
    }

    #[test]
    fn takeover_and_connection_lines() {
        let ev = RealtimeEvent::Terminated(TerminalReason::SessionTakenOver);
        assert_eq!(
            format_event(&ev, &names(), "me", &time).as_deref(),
            Some("now  -- another Zalo Web/PC session took over")
        );
        assert_eq!(event_json(&ev)["reason"], TAKEN_OVER);
        let ev = RealtimeEvent::Disconnected {
            reason: DisconnectReason::PingTimeout,
            retry_in: Duration::from_secs(4),
            attempt: 1,
        };
        assert_eq!(
            format_event(&ev, &names(), "me", &time).as_deref(),
            Some("now  -- disconnected: no pong in time; retrying in 4s")
        );
    }

    #[test]
    fn wanted_ids_and_json() {
        let ev = classify(
            521,
            0,
            json!({"groupMsgs": [{"msgId": "1", "uidFrom": "u3", "idTo": "g9", "content": "x"}]}),
        );
        assert_eq!(wanted_ids(&ev[0]), (vec!["u3"], vec!["g9"]));
        let j = event_json(&ev[0]);
        assert_eq!(j["event"], "message");
        assert_eq!(j["thread"], "group");
        assert_eq!(j["raw"]["content"], "x");
    }
}
