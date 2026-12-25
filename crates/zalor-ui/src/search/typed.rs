//! The filters typed into the search box ([`zalor_model::search_syntax`]) made into the
//! search's filter, and what to offer while one is being typed.

use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use zalor_model::search::Query;
use zalor_model::search_filter::Filter;
use zalor_model::search_syntax::{self, Day, Key, Kind, Op, Parsed, Term};
use zalor_model::{ConvId, State, Timestamp, UserId, direct_conv_id};

use crate::i18n::{t, tf};

/// People or chats one typed name stands for at most.
const MATCHES: usize = 50;
/// Suggestions offered.
const SUGGESTED: usize = 5;

/// A typed filter as shown: its words, and whether it names anything.
pub struct Chip {
    pub label: String,
    /// The typed piece, to take it out again.
    pub raw: String,
}

/// Whether `conv` may be named: not hidden, and the hidden ones are known.
fn listed(state: &State, conv: &ConvId) -> bool {
    !state.hidden_withheld() && !state.is_hidden(conv)
}

/// The people whose name `typed` is part of, best first, with their names.
fn people(state: &State, typed: &str) -> Vec<(UserId, String)> {
    let Some(q) = Query::new(typed) else {
        return Vec::new();
    };
    let me = state.account();
    let mut found: Vec<(u32, String, UserId)> = state
        .profiles()
        .filter(|p| listed(state, &direct_conv_id(&p.user_id)))
        .filter(|p| me.is_none_or(|me| me.user_id != p.user_id))
        .filter_map(|p| {
            let score = q.score(&p.display_name)?;
            Some((score, p.display_name.clone(), p.user_id.clone()))
        })
        .collect();
    // "me", or one's own name.
    if let Some(me) = me {
        let own = ["me", "toi", "minh"].contains(&q.tokens().join(" ").as_str());
        let score = q.score(&me.display_name).or(own.then_some(u32::MAX));
        if let Some(score) = score {
            found.push((score, t("search.you").to_owned(), me.user_id.clone()));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(MATCHES);
    found.into_iter().map(|(_, name, id)| (id, name)).collect()
}

/// The chats whose name `typed` is part of, best first.
fn chats(state: &State, typed: &str) -> Vec<(ConvId, String)> {
    let Some(q) = Query::new(typed) else {
        return Vec::new();
    };
    let mut found: Vec<(u32, String, ConvId)> = state
        .conversations()
        .filter(|c| listed(state, &c.id))
        .filter_map(|c| Some((q.score(&c.name)?, c.name.clone(), c.id.clone())))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(MATCHES);
    found.into_iter().map(|(_, name, id)| (id, name)).collect()
}

/// The unread chats, each with the time of its first unread message as far as it is loaded.
pub fn unread(state: &State) -> Vec<(ConvId, Timestamp)> {
    let me = state.account().map(|a| &a.user_id);
    state
        .conversations()
        .filter(|c| (c.unread > 0 || c.marked_unread) && listed(state, &c.id))
        .map(|c| {
            let wanted = usize::try_from(c.unread.max(1)).unwrap_or(1);
            let mut incoming: Vec<Timestamp> = state.messages(&c.id).map_or_else(Vec::new, |w| {
                w.iter()
                    .filter(|m| Some(&m.sender) != me)
                    .map(|m| m.ts)
                    .collect()
            });
            incoming.sort_unstable_by(|a, b| b.cmp(a));
            let since = incoming
                .get(wanted - 1)
                .or(incoming.last())
                .copied()
                .unwrap_or(c.last_activity);
            (c.id.clone(), since)
        })
        .collect()
}

/// The start of `day` here, and the start of the day after.
fn bounds(day: Day, today: NaiveDate) -> Option<(Timestamp, Timestamp)> {
    let date = match day {
        Day::Today => today,
        Day::Yesterday => today.pred_opt()?,
        Day::Date { year, month, day } => NaiveDate::from_ymd_opt(year, month, day)?,
    };
    let start = |d: NaiveDate| {
        Local
            .from_local_datetime(&d.and_time(NaiveTime::MIN))
            .earliest()
            .map(|t| Timestamp(t.timestamp_millis()))
    };
    Some((start(date)?, start(date.succ_opt()?)?))
}

fn day_text(day: Day) -> String {
    match day {
        Day::Today => t("find.today").to_owned(),
        Day::Yesterday => t("search.yesterday").to_owned(),
        Day::Date { year, month, day } => format!("{day:02}/{month:02}/{year}"),
    }
}

pub fn kind_text(kind: Kind) -> &'static str {
    t(match kind {
        Kind::Photo => "find.kind_photo",
        Kind::File => "find.kind_file",
        Kind::Link => "find.kind_link",
        Kind::Voice => "find.kind_voice",
        Kind::Poll => "find.kind_poll",
        Kind::Task => "find.kind_task",
        Kind::Location => "find.kind_location",
    })
}

/// Who or what a typed name stands for, said in a chip.
fn named(key: &'static str, typed: &str, names: &[String]) -> String {
    let who = match names {
        [] => tf("find.nobody", &[("name", typed)]),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    };
    tf(key, &[("name", &who)])
}

/// Adds the typed filters of `parsed` to `filter`, and returns their chips.
pub fn apply(state: &State, parsed: &Parsed, filter: &mut Filter, today: NaiveDate) -> Vec<Chip> {
    let mut chips = Vec::new();
    let mut senders: Option<Vec<UserId>> = None;
    let mut convs: Option<Vec<ConvId>> = None;
    let mut only_unread = false;
    for Term { op, raw } in &parsed.terms {
        let label = match op {
            Op::From(name) => {
                let found = people(state, name);
                let names: Vec<String> = found.iter().map(|f| f.1.clone()).collect();
                senders
                    .get_or_insert_default()
                    .extend(found.into_iter().map(|f| f.0));
                named("find.chip_from", name, &names)
            }
            Op::In(name) => {
                let found = chats(state, name);
                let names: Vec<String> = found.iter().map(|f| f.1.clone()).collect();
                convs
                    .get_or_insert_default()
                    .extend(found.into_iter().map(|f| f.0));
                named("find.chip_in", name, &names)
            }
            Op::Kind(kind) => {
                filter.kind = Some(*kind);
                kind_text(*kind).to_owned()
            }
            Op::Before(day) => {
                if let Some((start, _)) = bounds(*day, today) {
                    filter.to = Some(Timestamp(start.millis() - 1));
                }
                tf("find.chip_before", &[("date", &day_text(*day))])
            }
            Op::After(day) => {
                if let Some((_, end)) = bounds(*day, today) {
                    filter.from = Some(end);
                }
                tf("find.chip_after", &[("date", &day_text(*day))])
            }
            Op::On(day) => {
                if let Some((start, end)) = bounds(*day, today) {
                    filter.from = Some(start);
                    filter.to = Some(Timestamp(end.millis() - 1));
                }
                tf("find.chip_on", &[("date", &day_text(*day))])
            }
            Op::Unread => {
                only_unread = true;
                t("find.unread").to_owned()
            }
            Op::MentionsMe => {
                filter.mention = state.account().map(|a| a.user_id.clone());
                t("find.mentions_me").to_owned()
            }
        };
        chips.push(Chip {
            label,
            raw: raw.clone(),
        });
    }
    filter.senders = senders;
    narrow(state, filter, convs, only_unread);
    chips
}

/// Sets the chats a search is kept to.
pub fn narrow(state: &State, filter: &mut Filter, named: Option<Vec<ConvId>>, only_unread: bool) {
    let named = named.map(|c| c.into_iter().map(|c| (c, Timestamp(0))));
    filter.convs = match (named, only_unread) {
        (named, true) => {
            let mut unread = unread(state);
            if let Some(named) = named {
                let named: Vec<ConvId> = named.map(|n| n.0).collect();
                unread.retain(|(c, _)| named.contains(c));
            }
            Some(unread)
        }
        (named, false) => named.map(Iterator::collect),
    };
}

/// One thing offered while a filter is typed: what it reads as, and what the box holds then.
pub struct Suggestion {
    pub label: String,
    pub text: String,
}

/// What to offer for `text`, whose last piece is a filter being typed.
pub fn suggestions(state: &State, text: &str) -> Vec<Suggestion> {
    // A space, or a closed quote, ends the piece.
    let quotes = text.matches('"').count();
    if quotes % 2 == 0 && (text.ends_with(char::is_whitespace) || text.ends_with('"')) {
        return Vec::new();
    }
    // An open quote keeps its spaces.
    let start = if quotes % 2 == 1 {
        text.rfind('"').unwrap_or(0)
    } else {
        text.len()
    };
    // A space can be wider than a byte (U+00A0, U+3000).
    let start = text[..start]
        .char_indices()
        .rfind(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    let (before, piece) = text.split_at(start);
    let Some((word, typed)) = piece.split_once(':') else {
        return Vec::new();
    };
    let Some(key) = search_syntax::key(word) else {
        return Vec::new();
    };
    let typed = typed.trim_matches('"');
    let offer = |label: String, value: &str| {
        let value = if value.contains(' ') {
            format!("\"{value}\"")
        } else {
            value.to_owned()
        };
        Suggestion {
            label,
            text: format!("{before}{word}:{value} "),
        }
    };
    let starts = |value: &str| value.starts_with(&zalor_model::text::fold_vietnamese(typed));
    let mut offered: Vec<Suggestion> = match key {
        Key::From | Key::In if typed.is_empty() => Vec::new(),
        Key::From => people(state, typed)
            .into_iter()
            .take(SUGGESTED)
            .map(|(_, name)| offer(name.clone(), &name))
            .collect(),
        Key::In => chats(state, typed)
            .into_iter()
            .take(SUGGESTED)
            .map(|(_, name)| offer(name.clone(), &name))
            .collect(),
        Key::Type | Key::Has => Kind::ALL
            .into_iter()
            .filter(|k| starts(k.word()))
            .map(|k| offer(kind_text(k).to_owned(), k.word()))
            .collect(),
        Key::Before | Key::After | Key::On => [
            ("today", t("find.today")),
            ("yesterday", t("search.yesterday")),
        ]
        .into_iter()
        .filter(|(value, _)| starts(value))
        .map(|(value, label)| offer(label.to_owned(), value))
        .collect(),
        Key::Is => vec![offer(t("find.unread").to_owned(), "unread")],
        Key::Mentions => vec![offer(t("find.mentions_me").to_owned(), "me")],
    };
    // What is typed already is not offered.
    offered.retain(|s| s.text.trim_end() != text);
    offered
}

#[cfg(test)]
mod tests;
