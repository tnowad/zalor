//! `zalor contacts`: read-only checks of the contacts calls (`docs/re/contacts.md`). Prints
//! counts and the key names of each response, never names, numbers or ids. Nothing here sends,
//! accepts, blocks or changes anything; `--phone` looks up the number you give (use your own).

use clap::Args;
use serde_json::Value;
use zalo_client::api::contacts::{
    FindUser, GetRequestStatus, ListBlocked, ListRecommendations, ListSentRequests, RelatedGroups,
    normalize_phone,
};
use zalo_client::api::{ApiCall, GetFriends, GetMe, MeResp, from_value_lenient};

use crate::chat::Ctx;

#[derive(Args)]
pub struct ContactsArgs {
    /// Also look up this phone number with `friend/profile/get` (your own, to confirm the shape)
    #[arg(long, value_name = "PHONE")]
    pub phone: Option<String>,
    /// Look up your own number (read from your profile, never printed)
    #[arg(long, conflicts_with = "phone")]
    pub own: bool,
}

fn keys(v: &Value) -> String {
    match v {
        Value::Object(o) => o.keys().cloned().collect::<Vec<_>>().join(","),
        Value::Array(a) => a.first().map(keys).unwrap_or_default(),
        _ => String::new(),
    }
}

/// A value with strings and numbers blanked: the structure only.
fn shape(v: &Value) -> String {
    match v {
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!(
                    "{}:{}",
                    if k.chars().all(|c| c.is_ascii_digit()) && k.len() > 6 {
                        "<id>"
                    } else {
                        k
                    },
                    shape(v)
                ))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Array(a) => format!(
            "[{}{}]",
            a.len(),
            a.first()
                .map(|f| format!(" of {}", shape(f)))
                .unwrap_or_default()
        ),
        Value::String(_) => "str".into(),
        Value::Number(_) => "num".into(),
        other => other.to_string(),
    }
}

async fn show<C: ApiCall>(ctx: &Ctx, label: &str, call: &C) -> Option<Value> {
    match ctx.client.call_api_raw(call, &ctx.codec).await {
        Ok(v) => Some(v),
        Err(e) => {
            println!("{label}: error {e}");
            None
        }
    }
}

#[allow(clippy::too_many_lines)] // one printed line per call
pub async fn run(ctx: &Ctx, args: &ContactsArgs) -> anyhow::Result<()> {
    if let Some(v) = show(ctx, "recommendsv2/list", &ListRecommendations).await {
        let items = v.get("recommItems").and_then(Value::as_array);
        let requests = items.map_or(0, |i| {
            i.iter()
                .filter(|x| x.pointer("/dataInfo/recommType").and_then(Value::as_i64) == Some(2))
                .count()
        });
        println!(
            "recommendsv2/list: {} items, {requests} requests received; top keys [{}]; item keys [{}]; dataInfo keys [{}]",
            items.map_or(0, Vec::len),
            keys(&v),
            items.and_then(|i| i.first()).map(keys).unwrap_or_default(),
            items
                .and_then(|i| i.first())
                .and_then(|x| x.get("dataInfo"))
                .map(keys)
                .unwrap_or_default(),
        );
    }
    if let Some(v) = show(ctx, "requested/list", &ListSentRequests).await {
        let n = v.as_object().map_or(0, serde_json::Map::len);
        let first = v.as_object().and_then(|o| o.values().next());
        println!(
            "requested/list: {n} sent; entry keys [{}]; fReqInfo keys [{}]",
            first.map(keys).unwrap_or_default(),
            first
                .and_then(|f| f.get("fReqInfo"))
                .map(keys)
                .unwrap_or_default()
        );
    }
    if let Some(v) = show(ctx, "blocklistv2", &ListBlocked::default()).await {
        println!(
            "blocklistv2: {} blocked; top keys [{}]; entry keys [{}]",
            v.get("profiles")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
            keys(&v),
            v.get("profiles").map(keys).unwrap_or_default()
        );
    }
    if let Some(v) = show(ctx, "getfriends", &GetFriends::default()).await {
        let list = v.as_array().cloned().unwrap_or_default();
        let with_birthday = list
            .iter()
            .filter(|p| {
                p.get("sdob")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                    || p.get("dob").and_then(Value::as_i64).is_some_and(|d| d > 0)
            })
            .count();
        let sdob_shape = list
            .iter()
            .filter_map(|p| p.get("sdob").and_then(Value::as_str))
            .find(|s| !s.is_empty())
            .map(|s| {
                s.chars()
                    .map(|c| if c.is_ascii_digit() { '9' } else { c })
                    .collect::<String>()
            })
            .unwrap_or_default();
        if let Some(uid) = list
            .first()
            .and_then(|p| p.get("userId"))
            .and_then(Value::as_str)
        {
            if let Some(v) = show(
                ctx,
                "group/related",
                &RelatedGroups {
                    friend_ids: vec![uid.into()],
                },
            )
            .await
            {
                println!("group/related (one friend): {}", shape(&v));
            }
            if let Some(v) = show(ctx, "reqstatus", &GetRequestStatus { uid: uid.into() }).await {
                println!("reqstatus (one friend): keys [{}]", keys(&v));
            }
        }
        println!(
            "getfriends: {} friends, {with_birthday} with a birthday; sdob shape [{sdob_shape}]",
            list.len()
        );
    }
    let own = if args.own {
        let me = ctx
            .client
            .call_api_raw(&GetMe::default(), &ctx.codec)
            .await?;
        let me: MeResp = from_value_lenient(me)?;
        Some(me.profile.phone_number.to_string())
    } else {
        None
    };
    if let Some(phone) = args.phone.as_ref().or(own.as_ref()) {
        let Some(n) = normalize_phone(phone) else {
            anyhow::bail!("not a phone number");
        };
        if let Some(v) = show(ctx, "friend/profile/get", &FindUser::new(n)).await {
            println!("friend/profile/get: keys [{}]", keys(&v));
        }
    }
    Ok(())
}
