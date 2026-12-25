//! Commands that change state on the server: `send` (1-1 and group), `typing`, `read`, `react`
//! and `recall`. The 1-1 calls, reactions, read receipts and recall use
//! `zalo_client::api::unverified`: their shapes follow the official PC client but were not seen
//! on the wire yet (`docs/re/api-verification.md`), so every failure prints the server's
//! `error_code` and message as is.

pub use crate::cli::{
    MsgArgs, ReactArgs, ReactIcon, ReadArgs, RecallArgs, SendArgs, TargetType, ThreadArgs,
    TypingArgs,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, bail};
use serde_json::Value;
use zalo_client::api::unverified::{
    ClientMsgType, GroupReact, GroupUndo, React, ReactTarget, Reaction, SeenV2, SendText,
    UNDO_REFUSED, Undo, UserTyping,
};
use zalo_client::api::vanish::GetAutoDeleteConvers;
use zalo_client::api::{ApiCall, GetGroupRecent, GroupMsg, GroupRecent, GroupTyping, JsonString};
use zalo_client::api::{SendGroupText, SendResult};
use zalo_client::codec::SessionCodec;
use zalo_client::compose::{is_self, unwrap_json_string};
use zalo_client::sync2::{HistoryStore, to_group_msg};
use zalo_client::{ApiClient, ApiCode, Error, Transport};

use crate::chat::{Ctx, MAX_HISTORY, OutputArgs, parse, print_json};

impl ThreadArgs {
    /// `(group, id)`.
    fn thread(&self) -> (bool, &str) {
        match (&self.group, &self.user) {
            (Some(g), _) => (true, g),
            (None, Some(u)) => (false, u),
            (None, None) => (false, ""),
        }
    }
}

impl ReactIcon {
    /// The PC default config's `rIcon`/`rType` pairs (`docs/re/api-verification.md`).
    fn reaction(self) -> Reaction {
        let (icon, r_type) = match self {
            Self::Like => ("/-strong", 3),
            Self::Heart => ("/-heart", 5),
            Self::Haha => (":>", 0),
            Self::Wow => (":o", 32),
            Self::Cry => (":-((", 2),
            Self::Angry => (":-h", 20),
        };
        Reaction {
            icon: icon.into(),
            r_type,
            source: 6,
        }
    }
}

impl From<TargetType> for ClientMsgType {
    fn from(t: TargetType) -> Self {
        match t {
            TargetType::Text => Self::Text,
            TargetType::Photo => Self::Photo,
            TargetType::Sticker => Self::Sticker,
            TargetType::File => Self::File,
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// What to tell the user about a server error code.
fn code_hint(code: i64) -> &'static str {
    match code {
        UNDO_REFUSED => {
            "recall refused: the message is not yours, is too old to recall, or was already \
             recalled"
        }
        _ if ApiCode::from_code(code) == ApiCode::TrustedDeviceRequired => {
            "this chat needs a trusted device (end-to-end encrypted); zalor cannot use it"
        }
        _ => "if the session expired, run `zalor login` again",
    }
}

/// A failed call, with the server's `error_code` and message spelled out.
fn call_error(path: &str, e: &Error) -> anyhow::Error {
    match e {
        Error::SessionExpired { .. } => crate::exit::SessionExpired.into(),
        Error::Api { code, message, .. } => anyhow::anyhow!(
            "{path} failed: server error_code {}, error_message {message:?} ({})",
            code.code(),
            code_hint(code.code())
        ),
        other => anyhow::anyhow!("{path} failed: {other}"),
    }
}

async fn call<C: ApiCall>(ctx: &Ctx, call: &C) -> anyhow::Result<Value> {
    ctx.client
        .call_api_raw(call, &ctx.codec)
        .await
        .map_err(|e| call_error(C::PATH, &e))
}

/// Prints `raw` with `--json`, else `line`.
fn report(out: &OutputArgs, raw: &Value, line: &str) -> anyhow::Result<()> {
    if out.json {
        print_json(raw)
    } else {
        println!("{line}");
        Ok(())
    }
}

/// How long `send` waits for the disappearing times.
const TIME_WAIT: Duration = Duration::from_secs(10);

/// The disappearing time `send` gives its message: the chat's. A message must not lose a time
/// its chat has, so when the list cannot be read (it is **unverified**) nothing is sent, unless
/// `anyway`.
async fn chat_time<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    group: bool,
    id: &str,
    wait: Duration,
    anyway: bool,
) -> anyhow::Result<i64> {
    let call = client.call_api(&GetAutoDeleteConvers, codec);
    let why = match tokio::time::timeout(wait, call).await {
        Ok(Ok(list)) => {
            return Ok(list
                .convers
                .iter()
                .find(|c| c.is_group == group && c.dest_id.as_str() == id)
                .map_or(0, |c| c.ttl.max(0)));
        }
        Ok(Err(e)) => call_error(GetAutoDeleteConvers::PATH, &e),
        Err(_) => anyhow::anyhow!("no answer to {}", GetAutoDeleteConvers::PATH),
    };
    if !anyway {
        return Err(why.context(
            "cannot read the chat's disappearing-message time, so nothing was sent; \
             --without-timer-check sends without a time limit",
        ));
    }
    eprintln!("warning: {why}; sending without a time limit");
    Ok(0)
}

pub async fn send(ctx: &Ctx, args: &SendArgs) -> anyhow::Result<()> {
    let text = args.text.join(" ");
    if text.trim().is_empty() {
        bail!("the message is empty");
    }
    let (group, id) = args.to.thread();
    let ttl = chat_time(
        &ctx.client,
        &ctx.codec,
        group,
        id,
        TIME_WAIT,
        args.without_timer_check,
    )
    .await?;
    let (raw, client_id) = if group {
        let mut c = SendGroupText::new(id, text);
        c.ttl = ttl;
        (call(ctx, &c).await?, c.client_id)
    } else {
        let mut c = SendText::new(id, text);
        c.ttl = ttl;
        (call(ctx, &c).await?, c.client_id)
    };
    if args.out.json {
        return print_json(&raw);
    }
    let sent: SendResult = parse("send", raw)?;
    let flag = if group { "--group" } else { "--user" };
    println!(
        "Sent to {} {id} (msgId {}, cliMsgId {client_id}).",
        if group { "group" } else { "user" },
        sent.msg_id
    );
    println!(
        "  react:  zalor react {flag} {id} --msg {} --cli-msg-id {client_id} --type text",
        sent.msg_id
    );
    println!(
        "  recall: zalor recall {flag} {id} --msg {} --cli-msg-id {client_id}",
        sent.msg_id
    );
    Ok(())
}

pub async fn typing(ctx: &Ctx, args: &TypingArgs) -> anyhow::Result<()> {
    let (group, id) = args.to.thread();
    let raw = if group {
        call(ctx, &GroupTyping { grid: id.into() }).await?
    } else {
        call(ctx, &UserTyping::new(id)).await?
    };
    report(&args.out, &raw, &format!("Typing sent to {id}."))
}

/// The stored messages of a chat, oldest first: the synced copy (`zalor sync`) and, for a
/// group, the newest page of its server history.
async fn messages(ctx: &Ctx, group: bool, id: &str) -> anyhow::Result<Vec<GroupMsg>> {
    if let Ok(dir) = zalo_client::session::data_dir() {
        crate::local::unlock(&dir, &ctx.uid);
    }
    let store = HistoryStore::at_default_path(&ctx.uid).context("opening the history store")?;
    let mut out: Vec<GroupMsg> = match store
        .load(group, id)
        .context("reading the synced history")?
    {
        Some(stored) => {
            let conv = stored.to_synced();
            stored
                .messages
                .iter()
                .map(|m| to_group_msg(&conv, m, &ctx.uid))
                .collect()
        }
        None => Vec::new(),
    };
    if group {
        let raw = unwrap_json_string(call(ctx, &GetGroupRecent::newest(id, MAX_HISTORY)).await?);
        let page: GroupRecent = parse::<JsonString<GroupRecent>>("getrecentv2", raw)?.into_inner();
        out.extend(page.group_msgs);
    }
    Ok(out)
}

pub async fn read(ctx: &Ctx, args: &ReadArgs) -> anyhow::Result<()> {
    let mut msgs: Vec<GroupMsg> = messages(ctx, false, &args.user)
        .await?
        .into_iter()
        .filter(|m| !is_self(m.uid_from.as_str(), &ctx.uid) && m.msg_id.as_u64().is_some())
        .collect();
    if msgs.is_empty() {
        bail!(
            "no synced messages from user {} (1-1 messages come from the phone: run `zalor \
             sync` first)",
            args.user
        );
    }
    msgs.sort_by_key(GroupMsg::ts_ms);
    let skip = msgs.len().saturating_sub(args.limit as usize);
    let msgs = &msgs[skip..];
    let mut answers = Vec::new();
    for batch in SeenV2::batches(args.user.as_str(), msgs) {
        answers.push(call(ctx, &batch).await?);
    }
    report(
        &args.out,
        &Value::Array(answers),
        &format!(
            "Marked {} message(s) from user {} read (newest msgId {}).",
            msgs.len(),
            args.user,
            msgs.last()
                .map(|m| m.msg_id.to_string())
                .unwrap_or_default()
        ),
    )
}

/// The message `args` names, if the synced copy (or the group's recent history) has it.
async fn find(ctx: &Ctx, args: &MsgArgs) -> anyhow::Result<Option<GroupMsg>> {
    let (group, id) = args.to.thread();
    Ok(messages(ctx, group, id)
        .await?
        .into_iter()
        .find(|m| m.msg_id.as_str() == args.msg_id))
}

fn not_found(args: &MsgArgs, what: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "message {} is not in the synced copy{}; pass {what} (`zalor send` prints them)",
        args.msg_id,
        if args.to.group.is_some() {
            " or the group's recent history"
        } else {
            ""
        }
    )
}

pub async fn react(ctx: &Ctx, args: &ReactArgs) -> anyhow::Result<()> {
    let found = find(ctx, &args.msg).await?;
    let cli_msg_id = match (args.msg.cli_msg_id, &found) {
        (Some(c), _) => c,
        (None, Some(m)) => m
            .cli_msg_id
            .as_u64()
            .with_context(|| format!("message {} has no numeric cliMsgId", args.msg.msg_id))?,
        (None, None) => return Err(not_found(&args.msg, "--cli-msg-id and --type")),
    };
    let msg_type = match (args.kind, &found) {
        (Some(k), _) => k.into(),
        (None, Some(m)) => ClientMsgType::from_wire(&m.msg_type).with_context(|| {
            format!(
                "cannot react to a `{}` message (known: text, photo, sticker, file); pass \
                 --type to force one",
                m.msg_type
            )
        })?,
        (None, None) => return Err(not_found(&args.msg, "--type")),
    };
    let target = ReactTarget {
        msg_id: args.msg.msg_id.clone(),
        cli_msg_id,
        msg_type,
    };
    let reaction = args.icon.reaction();
    let (group, id) = args.msg.to.thread();
    let raw = if group {
        call(
            ctx,
            &GroupReact {
                target,
                reaction: reaction.clone(),
                client_id: now_ms(),
                grid: id.into(),
            },
        )
        .await?
    } else {
        call(
            ctx,
            &React {
                target,
                reaction: reaction.clone(),
                client_id: now_ms(),
                toid: id.into(),
            },
        )
        .await?
    };
    report(
        &args.out,
        &raw,
        &format!(
            "Reacted {} to message {} (type {}).",
            reaction.icon,
            args.msg.msg_id,
            msg_type.code()
        ),
    )
}

pub async fn recall(ctx: &Ctx, args: &RecallArgs) -> anyhow::Result<()> {
    let found = find(ctx, &args.msg).await?;
    if let Some(m) = &found
        && !is_self(m.uid_from.as_str(), &ctx.uid)
    {
        bail!(
            "message {} was sent by {}, not you; only your own messages can be recalled",
            args.msg.msg_id,
            m.uid_from
        );
    }
    let cli_msg_id = match (args.msg.cli_msg_id, &found) {
        (Some(c), _) => c.to_string(),
        (None, Some(m)) if !m.cli_msg_id.as_str().is_empty() => m.cli_msg_id.to_string(),
        _ => return Err(not_found(&args.msg, "--cli-msg-id")),
    };
    let (group, id) = args.msg.to.thread();
    let raw = if group {
        call(
            ctx,
            &GroupUndo {
                msg_id: args.msg.msg_id.clone(),
                client_id: now_ms(),
                cli_msg_id_undo: cli_msg_id,
                grid: id.into(),
            },
        )
        .await?
    } else {
        call(
            ctx,
            &Undo {
                msg_id: args.msg.msg_id.clone(),
                client_id: now_ms(),
                cli_msg_id_undo: cli_msg_id,
                toid: id.into(),
            },
        )
        .await?
    };
    report(
        &args.out,
        &raw,
        &format!("Recalled message {}.", args.msg.msg_id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use zalo_client::hosts::HostMap;
    use zalo_client::http::{ClientInfo, HttpResponse, TransportError};
    use zalo_client::testing::ScriptedTransport;

    /// `chat_time` of user `5` against a server that answers as `how` says.
    async fn time_from(how: &str, anyway: bool) -> anyhow::Result<i64> {
        let host = zalo_client::hosts::DomainType::Conversation.service_key();
        let hosts = HostMap::from_login(&serde_json::json!({
            "zpw_service_map_v3": {host: ["https://conversation.test"]}
        }));
        let info = ClientInfo::new("imei", "host");
        let client = ApiClient::new(ScriptedTransport::new(), info, hosts);
        let codec = SessionCodec::from_enk("MDEyMzQ1Njc4OWFiY2RlZg==").unwrap();
        let answer = match how {
            "refuses" => Some(r#"{"error_code":112,"error_message":"no","data":null}"#),
            "nonsense" => Some(r#"{"error_code":0,"error_message":"","data":"xx"}"#),
            _ => None,
        };
        let held = client.transport().hold("https://");
        if answer.is_some() {
            drop(held);
        } else {
            std::mem::forget(held);
        }
        client.transport().route("https://", move |_| match answer {
            Some(body) => Ok(HttpResponse {
                status: 200,
                body: body.into(),
            }),
            None => Err(TransportError::Timeout),
        });
        let wait = Duration::from_millis(50);
        chat_time(&client, &codec, false, "5", wait, anyway).await
    }

    #[tokio::test]
    async fn send_refuses_without_the_time_unless_told_to_go_on() {
        for how in ["refuses", "nonsense", "silent"] {
            let why = time_from(how, false).await.unwrap_err();
            let why = format!("{why:#}");
            assert!(why.contains("--without-timer-check"), "{how}: {why}");
            assert_eq!(time_from(how, true).await.unwrap(), 0, "{how}");
        }
    }

    #[test]
    fn errors_spell_out_the_server_code() {
        let e = call_error(
            "/api/message/undo",
            &Error::api(211, "Không thể thu hồi", None),
        );
        let s = e.to_string();
        assert!(s.contains("error_code 211"), "{s}");
        assert!(s.contains("recall refused"), "{s}");
        let s = call_error("/api/message/sms", &Error::api(10002, "x", None)).to_string();
        assert!(
            s.contains("error_code 10002") && s.contains("trusted device"),
            "{s}"
        );
        let s = call_error("/p", &Error::api(-1, "x", None)).to_string();
        assert!(s.contains("zalor login"), "{s}");
    }

    #[test]
    fn reactions_use_pc_pairs() {
        let r = ReactIcon::Like.reaction();
        assert_eq!((r.icon.as_str(), r.r_type, r.source), ("/-strong", 3, 6));
        assert_eq!(ReactIcon::Heart.reaction().r_type, 5);
    }

    #[test]
    fn thread_args_parse() {
        #[derive(clap::Parser)]
        struct T {
            #[command(flatten)]
            to: ThreadArgs,
        }
        assert_eq!(
            T::parse_from(["t", "--user", "1"]).to.thread(),
            (false, "1")
        );
        assert_eq!(
            T::parse_from(["t", "--group", "2"]).to.thread(),
            (true, "2")
        );
        assert!(T::try_parse_from(["t"]).is_err());
        assert!(T::try_parse_from(["t", "--user", "1", "--group", "2"]).is_err());
    }
}
