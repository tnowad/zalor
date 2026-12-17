//! The personal To-do board on the real client (`docs/re/todo.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` | `board/personal/todo/verify` (12603), paged by `scrollId` until it answers nothing |
//! | `Create` | the text as a message (`group/sendmsg` or `message/sms`, E2EE as a text), then `board/personal/todo/create` (12413) with the message as `extra` |
//! | `SetStatus` | `todo/status` (12418), then `board/personal/get` (12417) |
//! | `Delete` | `board/personal/delete` (12415) |
//! | `Remind` | `todo/ding` (12426) |
//!
//! Every call is unverified (taken from the PC bundle, not captured). A change made by someone
//! else arrives as a `chat.todo` message line and reaches the board through the model
//! (`State::todo_line`); nothing here opens the realtime channel.

use std::sync::{Arc, PoisonError};

use zalo_client::api::SendGroupText;
use zalo_client::api::todo::{
    CreateTodo, DATE_CUSTOM, DATE_NONE, DeleteTodo, DingTodo, GetTodo, NewTodo, SRC_EMPTY_SCREEN,
    STATUS_IN_PROCESS, STATUS_WAITING, SetTodoStatus, TodoItem, VerifyTodos,
};
use zalo_client::api::unverified::SendText;
use zalo_client::{Error, Transport};
use zalo_realtime::ThreadKind;
use zalor_model::{
    Assignee, ClientEvent, MsgId, NewTask, Task, TodoCommand, TodoEvent, TodoNotice, TodoStatus,
    UserId,
};

use super::{Live, composer, map};

/// A safety stop for the paged read (`__verifyTodoInternal` has none: it asks until empty).
const MAX_PAGES: usize = 200;

/// A task as the model has it. `me` (the account's uid) tells which conversation a task in a 1-1
/// chat belongs to (`getRelativeConvIds`: the other party); without it the task has none.
pub(super) fn task_of(item: &TodoItem, me: Option<&str>) -> Task {
    let conv = (!item.to_uid.is_empty()).then(|| {
        if item.is_group {
            map::conv_id(ThreadKind::Group, &item.to_uid)
        } else {
            let other = match me {
                Some(me) if item.creator != me => item.creator.as_str(),
                _ => item.to_uid.as_str(),
            };
            map::conv_id(ThreadKind::User, other)
        }
    });
    Task {
        id: item.id.clone(),
        creator: UserId::new(item.creator.as_str()),
        assignees: item
            .assignees
            .iter()
            .map(|a| Assignee {
                user: UserId::new(a.user_id.as_str()),
                status: TodoStatus::from_wire(a.status),
            })
            .collect(),
        watchers: item
            .watchers
            .iter()
            .map(|w| UserId::new(w.as_str()))
            .collect(),
        content: item.content.clone(),
        description: item.description.clone(),
        due: (item.due_date > 0).then_some(item.due_date),
        date_type: item.date_default_type,
        status: TodoStatus::from_wire(item.status),
        updated: item.update_time,
        conv: conv.filter(|_| me.is_some()),
        msg_id: (!item.msg_id.is_empty()).then(|| item.msg_id.clone()),
    }
}

/// The failure the PC client words for an error code: 166 "not allowed", 212 "not found".
fn notice(e: &Error, otherwise: TodoNotice) -> TodoNotice {
    match e.api_code().map(zalo_client::ApiCode::code) {
        Some(166) => TodoNotice::NotAllowed,
        Some(212) => TodoNotice::NotFound,
        _ => otherwise,
    }
}

fn emit<T: Transport + 'static>(live: &Live<T>, event: TodoEvent) {
    live.emit(ClientEvent::Todo(event));
}

pub(super) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: TodoCommand) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: TodoCommand) {
    match command {
        TodoCommand::Load => load(&live).await,
        TodoCommand::Create(new) => create(&live, new).await,
        TodoCommand::SetStatus { id, status } => set_status(&live, id, status).await,
        TodoCommand::Delete { id } => {
            let event = match live
                .api
                .call_api_raw(&DeleteTodo { id: id.clone() }, &live.codec)
                .await
            {
                Ok(_) => TodoEvent::Removed(id),
                Err(e) => {
                    log::warn!("deleting task {id} failed: {e}");
                    TodoEvent::Failed {
                        id: Some(id),
                        notice: notice(&e, TodoNotice::UpdateFailed),
                    }
                }
            };
            emit(&live, event);
        }
        TodoCommand::Remind { id } => {
            let event = match live
                .api
                .call_api_raw(&DingTodo { id: id.clone() }, &live.codec)
                .await
            {
                Ok(_) => TodoEvent::Notice(TodoNotice::Reminded),
                Err(e) => {
                    log::warn!("reminding about task {id} failed: {e}");
                    TodoEvent::Failed {
                        id: None,
                        notice: notice(&e, TodoNotice::UpdateFailed),
                    }
                }
            };
            emit(&live, event);
        }
    }
}

/// The precise cause of a failed call for the log: HTTP status with a body snippet, or the Zalo
/// error code, message and data. Long opaque tokens (keys, cookies, ciphertext) are redacted.
fn describe(e: &Error) -> String {
    fn snippet(s: &str) -> String {
        let cut: String = s.chars().take(300).collect();
        cut.split(|c: char| c.is_whitespace() || matches!(c, '"' | ',' | '{' | '}' | ':'))
            .filter(|w| !w.is_empty())
            .map(|w| if w.len() >= 32 { "<redacted>" } else { w })
            .collect::<Vec<_>>()
            .join(" ")
    }
    match e {
        Error::Http { status, body } => format!("HTTP status {status}, body: {}", snippet(body)),
        Error::Api {
            code,
            message,
            data,
        } => format!(
            "Zalo error_code {}, message {message:?}, data: {}",
            code.code(),
            snippet(&data.as_ref().map(ToString::to_string).unwrap_or_default())
        ),
        Error::Envelope(m) => format!("malformed response: {}", snippet(m)),
        other => format!("{other} ({other:?})"),
    }
}

/// Reads the whole board: `todo/verify` from `("", 0)`, again with each answer's `scrollId`, until
/// nothing new comes (`__verifyTodoInternal`).
async fn load<T: Transport + 'static>(live: &Live<T>) {
    // The PC client asks nothing of the board unless the server turned the feature on
    // (`getAllTodos`: `task_setting.enable_feature` must be 1; the client default is 0).
    if let Some(setting) = &live.task_setting
        && setting.get("enable_feature").and_then(serde_json::Value::as_i64) != Some(1)
    {
        log::info!("the to-do feature is off for this account (task_setting.enable_feature)");
        return emit(
            live,
            TodoEvent::Synced {
                tasks: Vec::new(),
                deleted: Vec::new(),
            },
        );
    }
    // Error -69 ("Too many request") locks the command for a while on the PC client
    // (`Request-Locker`: 2, 4, 8 minutes ...); asking again only extends it.
    let blocked = live
        .todo_blocked_until
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|t| std::time::Instant::now() < t);
    if blocked {
        log::warn!("the to-do board is rate limited (-69); not asking yet");
        return emit(live, TodoEvent::SyncFailed);
    }
    let mut scroll_id = String::new();
    let mut tasks: Vec<Task> = Vec::new();
    let mut deleted: Vec<String> = Vec::new();
    for page in 0..MAX_PAGES {
        let call = VerifyTodos {
            scroll_id: scroll_id.clone(),
            last_updated: 0,
        };
        let mut tries = 0;
        let result = loop {
            let r = live.api.call_api(&call, &live.codec).await;
            // `__verifyTodoInternal` asks again after error 112 (3 s) or a timeout (10 s), twice.
            let wait = match &r {
                Err(e)
                    if tries < 2 && e.api_code().map(zalo_client::ApiCode::code) == Some(112) =>
                {
                    Some(3)
                }
                Err(Error::Transport(_)) if tries < 2 => Some(10),
                _ => None,
            };
            match wait {
                Some(secs) => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                }
                None => break r,
            }
        };
        match result {
            Ok(r) => {
                if r.updated.is_empty() && r.deleted.is_empty() {
                    break;
                }
                tasks.extend(r.updated.iter().map(|t| task_of(t, Some(&live.uid))));
                deleted.extend(r.deleted);
                scroll_id = r.scroll_id;
            }
            Err(e) => {
                log::warn!(
                    "reading the to-do board failed (page {page}, scrollId {:?}): {}",
                    scroll_id,
                    describe(&e)
                );
                if e.api_code().map(zalo_client::ApiCode::code) == Some(-69) {
                    *live
                        .todo_blocked_until
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) =
                        Some(std::time::Instant::now() + std::time::Duration::from_secs(120));
                }
                if page == 0 {
                    return emit(live, TodoEvent::SyncFailed);
                }
                break;
            }
        }
    }
    // A task changed twice in one read: the later copy wins, and one deleted later is gone.
    let mut latest: Vec<Task> = Vec::new();
    for t in tasks {
        match latest.iter_mut().find(|x| x.id == t.id) {
            Some(x) => *x = t,
            None => latest.push(t),
        }
    }
    emit(
        live,
        TodoEvent::Synced {
            tasks: latest,
            deleted,
        },
    );
}

/// Sends `text` to a chat as a plain message (an end-to-end encrypted peer as an encrypted one)
/// and returns the id the server gave it.
async fn send_text<T: Transport + 'static>(
    live: &Live<T>,
    kind: ThreadKind,
    id: &str,
    client_id: i64,
    text: &str,
) -> Result<MsgId, String> {
    let sent = if kind == ThreadKind::User && super::e2ee::attach::is_peer(live, id) {
        return composer::send_text_e2ee(live, id, client_id, text).await;
    } else if kind == ThreadKind::Group {
        let call = SendGroupText {
            client_id,
            ..SendGroupText::new(id, text)
        };
        live.api.call_api(&call, &live.codec).await
    } else {
        let call = SendText {
            client_id,
            ..SendText::new(id, text)
        };
        live.api.call_api(&call, &live.codec).await
    };
    match sent {
        Ok(s) if !s.msg_id.is_empty() => Ok(MsgId::new(s.msg_id.as_str())),
        Ok(_) => Err("the server returned no message id".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Sends the task's text where the task lives and makes the task from that message.
async fn create<T: Transport + 'static>(live: &Live<T>, new: NewTask) {
    let Some((kind, id)) = map::parse_conv(&new.conv).map(|(k, i)| (k, i.to_owned())) else {
        return emit(
            live,
            TodoEvent::Failed {
                id: None,
                notice: TodoNotice::CreateSendFailed,
            },
        );
    };
    let client_id = composer::client_id(new.local_id);
    let sent = send_text(live, kind, &id, client_id, &new.text).await;
    // The message row settles whatever happens next.
    composer::e2ee_ack(live, new.conv.clone(), new.local_id, sent.clone());
    let msg_id = match sent {
        Ok(m) => m.as_str().to_owned(),
        Err(e) => {
            log::warn!("sending the task's message failed: {e}");
            return emit(
                live,
                TodoEvent::Failed {
                    id: None,
                    notice: TodoNotice::CreateSendFailed,
                },
            );
        }
    };
    let call = CreateTodo(NewTodo {
        content: new.text.clone(),
        description: new.description.clone(),
        assignees: new
            .assignees
            .iter()
            .map(|u| u.as_str().to_owned())
            .collect(),
        watchers: new.watchers.iter().map(|u| u.as_str().to_owned()).collect(),
        due_date: new.due.unwrap_or(-1),
        date_default_type: if new.due.is_some() {
            DATE_CUSTOM
        } else {
            DATE_NONE
        },
        status: if new.self_only {
            STATUS_IN_PROCESS
        } else {
            STATUS_WAITING
        },
        to_uid: id,
        is_group: kind == ThreadKind::Group,
        cli_msg_id: client_id.to_string(),
        msg_id,
        owner: live.uid.clone(),
        schedule: None,
        src: SRC_EMPTY_SCREEN,
    });
    let event = match live.api.call_api(&call, &live.codec).await {
        Ok(item) if !item.id.is_empty() => TodoEvent::Created(task_of(&item, Some(&live.uid))),
        Ok(_) => TodoEvent::Failed {
            id: None,
            notice: TodoNotice::CreateFailed,
        },
        Err(e) => {
            log::warn!("creating the task failed: {e}");
            TodoEvent::Failed {
                id: None,
                notice: match e.api_code().map(zalo_client::ApiCode::code) {
                    Some(166) => TodoNotice::CannotAssign,
                    _ => TodoNotice::CreateFailed,
                },
            }
        }
    };
    emit(live, event);
}

/// Changes the account's own status, then reads the task again for what the service holds.
async fn set_status<T: Transport + 'static>(live: &Live<T>, id: String, status: TodoStatus) {
    let call = SetTodoStatus {
        id: id.clone(),
        status: status.wire(),
    };
    if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
        log::warn!("changing the status of task {id} failed: {e}");
        return emit(
            live,
            TodoEvent::Failed {
                id: Some(id),
                notice: notice(&e, TodoNotice::UpdateFailed),
            },
        );
    }
    match live
        .api
        .call_api(&GetTodo { id: id.clone() }, &live.codec)
        .await
    {
        Ok(item) if !item.id.is_empty() => {
            emit(live, TodoEvent::Changed(task_of(&item, Some(&live.uid))));
        }
        // The change is made; the optimistic copy stays.
        other => {
            if let Err(e) = other {
                log::warn!("reading task {id} after the change failed: {e}");
            }
        }
    }
}

/// `ConvId` of a task's conversation, for tests.
#[cfg(test)]
fn conv_of(item: &TodoItem, me: &str) -> Option<zalor_model::ConvId> {
    task_of(item, Some(me)).conv
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(v: &serde_json::Value) -> TodoItem {
        TodoItem::from_value(v).unwrap()
    }

    #[test]
    fn a_group_task_belongs_to_its_group() {
        let t = item(&json!({"id": 1, "creator": "5", "extra": {"toUid": "77", "isGroup": true}}));
        assert_eq!(conv_of(&t, "9").unwrap().as_str(), "g:77");
    }

    #[test]
    fn a_one_to_one_task_belongs_to_the_other_party() {
        let t = item(&json!({"id": 1, "creator": "5", "extra": {"toUid": "8", "isGroup": false}}));
        // Made by someone else: the chat is with the creator.
        assert_eq!(conv_of(&t, "9").unwrap().as_str(), "u:5");
        // Made by me: the chat is with the one it was sent to.
        assert_eq!(conv_of(&t, "5").unwrap().as_str(), "u:8");
    }

    #[test]
    fn statuses_and_due_dates_carry_over() {
        let t = item(&json!({"id": 1, "creator": "5", "status": 0, "dueDate": -1,
            "assignees": [{"userId": "9", "status": 1}], "updateTime": 12}));
        let task = task_of(&t, Some("9"));
        assert_eq!(task.due, None);
        assert_eq!(task.assignees[0].status, TodoStatus::Done);
        assert_eq!(task.status, TodoStatus::InProcess);
        assert_eq!(task.updated, 12);
    }
}
