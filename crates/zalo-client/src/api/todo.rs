//! The personal To-do board: tasks assigned to and by the account (`docs/re/todo.md`).
//!
//! **Unverified**: none of these calls was captured on the wire. The shapes are those of the PC
//! bundle's request layer (`createTodo`, `updateTodo`, `deleteTodo`, `updateTodoStatus`,
//! `getTodoDetail`, `todoDing`, `verifyTodo`, all on the `boards` host) and of the models that
//! read the answers (`classifyTodoItem`, `createTodoFromRawObject`, `__verifyTodoInternal`).
//!
//! A task is read leniently ([`TodoItem::from_value`]): numbers may come as strings, `assignees`
//! and `watchers` as lists of ids or of objects, `extra` as an object or a JSON string.

use std::fmt;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use super::ApiCall;
use super::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `TODO_STATUS`: the assignee has not accepted the task.
pub const STATUS_WAITING: i64 = -1;
/// `TODO_STATUS`: accepted and being worked on.
pub const STATUS_IN_PROCESS: i64 = 0;
/// `TODO_STATUS`: finished.
pub const STATUS_DONE: i64 = 1;

/// `TODO_DATE_TYPE`: no due date.
pub const DATE_NONE: i64 = 0;
/// `TODO_DATE_TYPE`: a date picked by hand.
pub const DATE_CUSTOM: i64 = 5;

/// `CREATE_TODO_SRC.EMPTY_SCR`: created from the board's empty screen (sent as `src`).
pub const SRC_EMPTY_SCREEN: i64 = 3;
/// `CREATE_TODO_SRC.MSG_MENU`: created from a message's menu.
pub const SRC_MESSAGE_MENU: i64 = 2;

/// The longest task title: `MAX_TODO_CONTENT` (2000, longer is cut to 1997 characters and "...").
pub const MAX_CONTENT: usize = 2000;
/// `MAX_TODO_DESCRIPTION`.
pub const MAX_DESCRIPTION: usize = 100;

/// One assignee of a task and where they are with it.
#[derive(Clone, PartialEq, Eq)]
pub struct TodoAssignee {
    pub user_id: String,
    /// [`STATUS_WAITING`], [`STATUS_IN_PROCESS`] or [`STATUS_DONE`].
    pub status: i64,
}

zalo_redact::redacted_debug!(struct TodoAssignee { status });

/// A task as the board service holds it.
#[derive(Clone, Default, PartialEq)]
pub struct TodoItem {
    pub id: String,
    pub creator: String,
    pub assignees: Vec<TodoAssignee>,
    /// Followers (the board's "Follow" tab, `watchers`).
    pub watchers: Vec<String>,
    pub content: String,
    pub description: String,
    /// The due time in Unix milliseconds; 0 or less for none.
    pub due_date: i64,
    pub date_default_type: i64,
    /// The task's own status (a creator's view; an assignee's is in [`Self::assignees`]).
    pub status: i64,
    /// Unix milliseconds of the last change.
    pub update_time: i64,
    /// `extra.toUid`: the conversation the task belongs to (a user id, or a raw group id).
    pub to_uid: String,
    /// `extra.isGroup`.
    pub is_group: bool,
    /// `extra.msgId`: the message the task was made from.
    pub msg_id: String,
    /// The repeat schedule, as sent (`{startTime, repeat, endTime}`).
    pub schedule: Option<Value>,
}

zalo_redact::redacted_debug!(struct TodoItem { due_date, date_default_type, status, update_time, is_group });

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn number(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => NumStr::new(s.as_str()).as_i64().unwrap_or(0),
        _ => 0,
    }
}

/// A member of `assignees`/`watchers`: a bare id or an object with `userId`, `uid` or `id`.
fn member(v: &Value) -> Option<(String, Option<i64>)> {
    match v {
        Value::String(_) | Value::Number(_) => {
            Some((text(Some(v)), None)).filter(|(i, _)| !i.is_empty())
        }
        Value::Object(o) => {
            let id = ["userId", "uid", "id"]
                .iter()
                .map(|k| text(o.get(*k)))
                .find(|s| !s.is_empty())?;
            Some((id, o.get("status").map(|s| number(Some(s)))))
        }
        _ => None,
    }
}

/// A list that may arrive as a JSON string.
fn list(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        // An object keyed by user id (`{uid: {status}}`).
        Some(Value::Object(o)) => o
            .iter()
            .map(|(k, v)| {
                let mut m = v.as_object().cloned().unwrap_or_default();
                m.insert("userId".into(), json!(k));
                Value::Object(m)
            })
            .collect(),
        _ => Vec::new(),
    }
}

impl TodoItem {
    /// Reads a task, or `None` without an id.
    pub fn from_value(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let id = text(o.get("id"));
        if id.is_empty() {
            return None;
        }
        let status = number(o.get("status"));
        let extra = match o.get("extra") {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let assignees = list(o.get("assignees"))
            .iter()
            .filter_map(member)
            .map(|(user_id, st)| TodoAssignee {
                user_id,
                status: st.unwrap_or(status),
            })
            .collect();
        let watchers = list(o.get("watchers"))
            .iter()
            .filter_map(member)
            .map(|(id, _)| id)
            .collect();
        let schedule = o
            .get("schedule")
            .filter(|s| s.is_object() && s.get("startTime").is_some())
            .cloned();
        Some(Self {
            id,
            creator: text(o.get("creator")),
            assignees,
            watchers,
            content: text(o.get("content")),
            description: text(o.get("description")),
            due_date: ["dueDate", "due_date"]
                .iter()
                .map(|k| number(o.get(*k)))
                .find(|n| *n != 0)
                .unwrap_or(0),
            date_default_type: ["dateDefaultType", "date_default_type"]
                .iter()
                .map(|k| number(o.get(*k)))
                .find(|n| *n != 0)
                .unwrap_or(0),
            status,
            update_time: number(o.get("updateTime")),
            to_uid: text(extra.get("toUid")),
            is_group: extra
                .get("isGroup")
                .is_some_and(|g| g.as_bool().unwrap_or(false) || g.as_i64() == Some(1)),
            msg_id: text(extra.get("msgId")),
            schedule,
        })
    }
}

impl<'de> Deserialize<'de> for TodoItem {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Ok(Self::from_value(&v).unwrap_or_default())
    }
}

/// What `todo/verify` answers: the tasks changed and removed since the last sync, and the cursor
/// to continue from (`scrollId`). Both lists empty means the sync is complete.
#[derive(Clone, Default, PartialEq)]
pub struct TodoSync {
    pub scroll_id: String,
    pub timestamp: i64,
    pub updated: Vec<TodoItem>,
    pub deleted: Vec<String>,
}

zalo_redact::redacted_debug!(struct TodoSync { timestamp });

impl<'de> Deserialize<'de> for TodoSync {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let o = v.as_object().cloned().unwrap_or_default();
        let arr = |k: &str| {
            o.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        Ok(Self {
            scroll_id: text(o.get("scrollId")),
            timestamp: number(o.get("timestamp")),
            updated: arr("updated")
                .iter()
                .filter_map(TodoItem::from_value)
                .collect(),
            // Strings, numbers or `{id, ts}` objects.
            deleted: arr("deleted")
                .iter()
                .map(|d| match d {
                    Value::Object(m) => text(m.get("id")),
                    other => text(Some(other)),
                })
                .filter(|s| !s.is_empty())
                .collect(),
        })
    }
}

/// `GET {boards}/api/board/personal/todo/verify` (12603): the changes since `last_updated`.
/// Params `{scrollId, lastUpdatedTime, imei}`. The PC client starts with `("", 0)` and calls
/// again with the answer's `scrollId` until `updated` and `deleted` are both empty
/// (`__verifyTodoInternal`).
#[derive(Clone, PartialEq, Eq)]
pub struct VerifyTodos {
    pub scroll_id: String,
    pub last_updated: i64,
}

zalo_redact::redacted_debug!(struct VerifyTodos { last_updated });

impl ApiCall for VerifyTodos {
    const COMMAND_ID: u32 = 12603;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/todo/verify";
    const METHOD: Method = Method::Get;
    type Response = TodoSync;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("scrollId", self.scroll_id.as_str())
                .with("lastUpdatedTime", self.last_updated)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// A task to create (`createTodoFromRawObject`).
#[derive(Clone, PartialEq)]
pub struct NewTodo {
    pub content: String,
    pub description: String,
    pub assignees: Vec<String>,
    pub watchers: Vec<String>,
    /// Unix milliseconds; `-1` for none (`dueDate = -1` when `dateDefaultType` is no date).
    pub due_date: i64,
    pub date_default_type: i64,
    /// [`STATUS_IN_PROCESS`] when the creator is the only assignee, else [`STATUS_WAITING`].
    pub status: i64,
    /// `extra`: where the task lives and the message it was made from.
    pub to_uid: String,
    pub is_group: bool,
    pub msg_id: String,
    pub cli_msg_id: String,
    /// The creator's own id (`ownerMsgUId`).
    pub owner: String,
    pub schedule: Option<Value>,
    pub src: i64,
}

zalo_redact::redacted_debug!(struct NewTodo { due_date, date_default_type, status, is_group, src });

impl NewTodo {
    /// `extra` as the PC client builds it (`processSendMessageAndCreateTask`).
    fn extra(&self) -> Value {
        json!({
            "msgId": self.msg_id,
            "toUid": self.to_uid,
            "isGroup": self.is_group,
            "cliMsgId": self.cli_msg_id,
            "msgType": 1,
            "mention": [],
            "ownerMsgUId": self.owner,
            "message": self.content,
        })
    }
}

fn json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn ids_text(ids: &[String]) -> String {
    json_text(&Value::Array(ids.iter().map(|i| json!(i)).collect()))
}

/// `POST {boards}/api/board/personal/todo/create` (12413). Params
/// `{assignees, dueDate, content, description, extra, dateDefaultType, status, watchers,
/// schedule, src, imei}`; `assignees`, `extra` and `watchers` are JSON texts. Answers the task.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateTodo(pub NewTodo);

impl ApiCall for CreateTodo {
    const COMMAND_ID: u32 = 12413;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/todo/create";
    const METHOD: Method = Method::Post;
    type Response = TodoItem;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let t = &self.0;
        Some(
            Params::new()
                .with("assignees", ids_text(&t.assignees))
                .with("dueDate", t.due_date)
                .with("content", t.content.as_str())
                .with("description", t.description.as_str())
                .with("extra", json_text(&t.extra()))
                .with("dateDefaultType", t.date_default_type)
                .with("status", t.status)
                .with("watchers", ids_text(&t.watchers))
                .with("schedule", t.schedule.clone().unwrap_or(Value::Null))
                .with("src", t.src)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST .../api/board/personal/todo/update` (12414): changes a task. Params
/// `{id, assignees, content, creator, dateDefaultType, description, dueDate, extra, watchers,
/// status, updateTime, schedule}` (the editor's `delete updateTime` happens before, the task's
/// own `extra` is sent back without `msg_id`). Answers the task.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateTodo {
    pub item: TodoItem,
}

impl ApiCall for UpdateTodo {
    const COMMAND_ID: u32 = 12414;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/todo/update";
    const METHOD: Method = Method::Post;
    type Response = TodoItem;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        let t = &self.item;
        let ids: Vec<String> = t.assignees.iter().map(|a| a.user_id.clone()).collect();
        let mut extra = Map::new();
        extra.insert("toUid".into(), json!(t.to_uid));
        extra.insert("isGroup".into(), json!(t.is_group));
        Some(
            Params::new()
                .with("id", t.id.as_str())
                .with("assignees", ids_text(&ids))
                .with("content", t.content.as_str())
                .with("creator", t.creator.as_str())
                .with("dateDefaultType", t.date_default_type)
                .with("description", t.description.as_str())
                .with("dueDate", t.due_date)
                .with("extra", json_text(&Value::Object(extra)))
                .with("watchers", ids_text(&t.watchers))
                .with("status", t.status)
                .with("schedule", t.schedule.clone().unwrap_or(Value::Null)),
        )
    }
}

/// `GET .../api/board/personal/todo/status` (12418): the account's own status on a task (accept,
/// complete, reopen). Params `{id, status, imei}`. The answer is not read. Error 166 is "not
/// yours", 212 "the task is gone".
#[derive(Clone, PartialEq, Eq)]
pub struct SetTodoStatus {
    pub id: String,
    pub status: i64,
}

zalo_redact::redacted_debug!(struct SetTodoStatus { status });

impl ApiCall for SetTodoStatus {
    const COMMAND_ID: u32 = 12418;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/todo/status";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("id", id_value(&self.id))
                .with("status", self.status)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET .../api/board/personal/delete` (12415): deletes a task (its creator only). Params
/// `{id}`.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteTodo {
    pub id: String,
}

zalo_redact::redacted_debug!(
    struct DeleteTodo {}
);

impl ApiCall for DeleteTodo {
    const COMMAND_ID: u32 = 12415;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/delete";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("id", id_value(&self.id)))
    }
}

/// `GET .../api/board/personal/get` (12417): one task. Params `{id, imei}`. Answers the task.
#[derive(Clone, PartialEq, Eq)]
pub struct GetTodo {
    pub id: String,
}

zalo_redact::redacted_debug!(
    struct GetTodo {}
);

impl ApiCall for GetTodo {
    const COMMAND_ID: u32 = 12417;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/get";
    const METHOD: Method = Method::Get;
    type Response = TodoItem;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("id", id_value(&self.id))
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET .../api/board/personal/todo/ding` (12426): asks the assignees to update a task ("Remind",
/// the creator's button). Params `{taskIds: [id]}`.
#[derive(Clone, PartialEq, Eq)]
pub struct DingTodo {
    pub id: String,
}

zalo_redact::redacted_debug!(
    struct DingTodo {}
);

impl ApiCall for DingTodo {
    const COMMAND_ID: u32 = 12426;
    const DOMAIN: DomainType = DomainType::Board;
    const PATH: &'static str = "/api/board/personal/todo/ding";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("taskIds", json!([id_value(&self.id)])))
    }
}

/// An id as the bundle sends it: the number when it is one.
fn id_value(id: &str) -> Value {
    NumStr::new(id)
        .as_u64()
        .map_or_else(|| json!(id), |n| json!(n))
}

impl fmt::Display for TodoItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "task {} ({})", self.id, self.content)
    }
}
