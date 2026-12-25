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

pub(super) mod todo_store;
use std::sync::Arc;

use rand_core::RngCore as _;
use zalo_client::api::SendGroupText;
use zalo_client::api::todo::{
    CreateTodo, DATE_CUSTOM, DATE_NONE, DeleteTodo, DingTodo, GetTodo, NewTodo, SRC_EMPTY_SCREEN,
    STATUS_IN_PROCESS, STATUS_WAITING, SetTodoStatus, TodoAssignee, TodoItem, UpdateTodo,
    VerifyTodos,
};
use zalo_client::api::unverified::SendText;
use zalo_client::{Error, SignedPlainCodec, Transport};
use zalo_realtime::ThreadKind;
use zalor_model::{
    Assignee, ClientEvent, MsgId, NewTask, Schedule, Task, TodoCommand, TodoEvent, TodoNotice,
    TodoStatus, UserId,
};

use super::{Live, composer, map};
use todo_store::{Block, Plan, Setting, Stored, plan};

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
        schedule: item.schedule.as_ref().and_then(schedule_of),
    }
}

/// `{startTime, repeat, endTime}` as the model has it.
fn schedule_of(v: &serde_json::Value) -> Option<Schedule> {
    let start = v.get("startTime").and_then(|s| {
        s.as_i64()
            .or_else(|| s.as_str().and_then(|s| s.parse().ok()))
    })?;
    Some(Schedule {
        start,
        cron: v
            .get("repeat")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

fn schedule_wire(s: &Schedule) -> serde_json::Value {
    serde_json::json!({"startTime": s.start, "repeat": s.cron, "endTime": s.end()})
}

/// An edited task as `todo/update` takes it.
fn item_of(task: &Task) -> TodoItem {
    let (to_uid, is_group) = task
        .conv
        .as_ref()
        .and_then(map::parse_conv)
        .map_or_else(Default::default, |(kind, id)| {
            (id.to_owned(), kind == ThreadKind::Group)
        });
    TodoItem {
        id: task.id.clone(),
        creator: task.creator.as_str().to_owned(),
        assignees: task
            .assignees
            .iter()
            .map(|a| TodoAssignee {
                user_id: a.user.as_str().to_owned(),
                status: a.status.wire(),
            })
            .collect(),
        watchers: task
            .watchers
            .iter()
            .map(|w| w.as_str().to_owned())
            .collect(),
        content: task.content.clone(),
        description: task.description.clone(),
        due_date: task.due.unwrap_or(-1),
        date_default_type: task.date_type,
        status: task.status.wire(),
        update_time: task.updated,
        to_uid,
        is_group,
        msg_id: task.msg_id.clone().unwrap_or_default(),
        schedule: task.schedule.as_ref().map(schedule_wire),
    }
}

/// The creator's edit.
async fn update<T: Transport + 'static>(live: &Live<T>, task: Task) {
    let call = UpdateTodo {
        item: item_of(&task),
    };
    let event = match live.api.call_api(&call, &live.codec).await {
        // An answer without the task: the optimistic copy stands.
        Ok(item) if item.id.is_empty() => TodoEvent::Changed(task),
        Ok(item) => {
            let mut answered = task_of(&item, Some(&live.uid));
            answered.conv = task.conv.or(answered.conv);
            TodoEvent::Changed(answered)
        }
        Err(e) => {
            log::warn!("updating task {} failed: {e}", task.id);
            TodoEvent::Failed {
                id: Some(task.id),
                notice: notice(&e, TodoNotice::UpdateFailed),
            }
        }
    };
    remember(live, &event).await;
    emit(live, event);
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
        TodoCommand::Update(task) => update(&live, *task).await,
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
            remember(&live, &event).await;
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

/// The cause of a failed call for the log: the HTTP status or the Zalo error code and message,
/// never the body or the data (a to-do's text comes back in them).
fn describe(e: &Error) -> String {
    match e {
        Error::Http { status, .. } => format!("HTTP status {status}"),
        other => other.to_string(),
    }
}

/// `task_setting.enable_repeat == 1`: the editor offers a reminder.
fn repeat_on(setting: Option<&serde_json::Value>) -> bool {
    setting
        .and_then(|s| s.get("enable_repeat"))
        .and_then(serde_json::Value::as_i64)
        == Some(1)
}

/// What `task_setting` lets the account do.
fn announce_setting<T: Transport + 'static>(live: &Live<T>, setting: Setting) {
    emit(live, TodoEvent::Enabled(setting.enabled));
    emit(
        live,
        TodoEvent::Repeat(repeat_on(live.task_setting().as_ref())),
    );
}

/// Reads the board as `getAllTodos` does: nothing unless the feature is on; the stored tasks
/// while the last read is younger than `verify_time`; else `todo/verify` from the stored cursor,
/// again with each answer's `scrollId`, until nothing new comes (`__verifyTodoInternal`).
async fn load<T: Transport + 'static>(live: &Live<T>) {
    let setting = Setting::of(live.task_setting().as_ref());
    announce_setting(live, setting);
    if !setting.enabled {
        log::info!("the to-do feature is off for this account (task_setting.enable_feature)");
        return emit(
            live,
            TodoEvent::Synced {
                tasks: Vec::new(),
                deleted: Vec::new(),
            },
        );
    }
    let mut stored = read_stored(live).await;
    let now = map::now().millis();
    let (mut scroll_id, last_updated, reset) = match plan(&stored, &setting, now) {
        Plan::Cached => return emit_stored(live, &stored, Vec::new()),
        Plan::Verify {
            scroll_id,
            last_updated,
            reset,
        } => (scroll_id, last_updated, reset),
    };
    // Error -69 locks the call for a while on the PC client (`Request-Locker`); until then it
    // answers from what it has.
    if stored.block.is_some_and(|b| b.is_active(now)) {
        log::warn!("the to-do board is rate limited (-69); showing the stored tasks");
        if stored.last_updated36 > 0 {
            emit_stored(live, &stored, Vec::new());
        } else {
            emit(live, TodoEvent::SyncFailed);
        }
        return;
    }
    let mut dropped: Vec<String> = Vec::new();
    if reset {
        dropped = std::mem::take(&mut stored.tasks).into_keys().collect();
    }
    let mut failed = false;
    for page in 0..MAX_PAGES {
        let call = VerifyTodos {
            scroll_id: scroll_id.clone(),
            last_updated,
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
                stored.block = None;
                let ts = if r.timestamp > 0 { r.timestamp } else { now };
                stored.record(last_updated, &r.scroll_id, ts, &live.uid);
                if r.updated.is_empty() && r.deleted.is_empty() {
                    break;
                }
                for t in r.updated.iter().map(|t| task_of(t, Some(&live.uid))) {
                    stored.tasks.insert(t.id.clone(), t);
                }
                for id in &r.deleted {
                    stored.tasks.remove(id);
                }
                dropped.extend(r.deleted);
                scroll_id = r.scroll_id;
            }
            Err(e) => {
                log::warn!(
                    "reading the to-do board failed (page {page}, scrollId {:?}): {}",
                    scroll_id,
                    describe(&e)
                );
                if e.api_code().map(zalo_client::ApiCode::code) == Some(-69) {
                    let random = f64::from(rand_core::OsRng.next_u32()) / f64::from(u32::MAX);
                    stored.block = Some(Block::hit(stored.block, map::now().millis(), random));
                }
                failed = page == 0;
                break;
            }
        }
    }
    write_stored(live, &stored).await;
    if failed && stored.tasks.is_empty() {
        return emit(live, TodoEvent::SyncFailed);
    }
    emit_stored(live, &stored, dropped);
}

impl<T: Transport + 'static> Live<T> {
    /// `task_setting` as the sign-in knows it.
    pub(super) fn task_setting(&self) -> Option<serde_json::Value> {
        self.task_setting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Tells the model whether the feature is on and, when the session never stored the setting
/// (a session from before it was), asks for it as the PC client does at start: `getServerInfo`
/// carries `setttings.features.task_setting`. The answer is kept in the session.
pub(super) fn start<T: Transport + 'static, P: super::Platform>(
    live: &Arc<Live<T>>,
    platform: Arc<P>,
    session: &zalo_client::Session,
    hints: zalo_client::login::qr::ServerHints,
) {
    let known = live.task_setting();
    emit(
        live,
        TodoEvent::Enabled(Setting::of(known.as_ref()).enabled),
    );
    // Reminders go by the board as last seen here: Zalo is not asked until it is opened.
    if Setting::of(known.as_ref()).enabled {
        let live = live.clone();
        tokio::spawn(async move {
            let stored = read_stored(&live).await;
            if !stored.tasks.is_empty() {
                emit(
                    &live,
                    TodoEvent::Stored(stored.tasks.into_values().collect()),
                );
            }
        });
    }
    if known.is_some() {
        return;
    }
    let (live, mut session) = (live.clone(), session.clone());
    tokio::spawn(async move {
        let answer =
            zalo_client::login::qr::fetch_server_info(&live.api, &SignedPlainCodec, hints).await;
        let setting = match answer {
            Ok(info) => zalo_client::login::qr::task_setting_of_server_info(&info),
            Err(e) => {
                log::warn!("getServerInfo for the to-do setting failed: {e}");
                None
            }
        };
        let Some(setting) = setting else {
            return;
        };
        emit(
            &live,
            TodoEvent::Enabled(Setting::of(Some(&setting)).enabled),
        );
        *live
            .task_setting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(setting.clone());
        session.task_setting = Some(setting);
        // Not after sign-out: the removed session would come back.
        let fence = live.fence.clone();
        let saved = tokio::task::spawn_blocking(move || {
            // Nor after `zalor logout`, which the runner may not have seen yet.
            fence.write(|| {
                if crate::real::files::sign_out::noted(&*platform, &session.uid) {
                    return Ok(());
                }
                // Not over another account's login (`zalor login --add` while this runs).
                match platform.load_session() {
                    Ok(Some(stored)) if stored.uid != session.uid => Ok(()),
                    _ => platform.save_session(&session),
                }
            })
        })
        .await;
        if !matches!(saved, Ok(None | Some(Ok(())))) {
            log::warn!("cannot store the to-do setting in the session");
        }
    });
}

/// The account's stored board state (empty without a data directory).
async fn read_stored<T: Transport + 'static>(live: &Live<T>) -> Stored {
    let Some(root) = live.sync_root.clone() else {
        return Stored::default();
    };
    let uid = live.uid.clone();
    tokio::task::spawn_blocking(move || todo_store::load(&root, &uid))
        .await
        .unwrap_or_default()
}

async fn write_stored<T: Transport + 'static>(live: &Live<T>, stored: &Stored) {
    let Some(root) = live.sync_root.clone() else {
        return;
    };
    let (uid, stored) = (live.uid.clone(), stored.clone());
    let fence = live.fence.clone();
    let _ =
        tokio::task::spawn_blocking(move || fence.write(|| todo_store::save(&root, &uid, &stored)))
            .await;
}

/// Keeps a change made here in the stored board, so that a restart does not remind of a task
/// that was finished or deleted since the last read.
async fn remember<T: Transport + 'static>(live: &Live<T>, event: &TodoEvent) {
    let mut stored = read_stored(live).await;
    match event {
        TodoEvent::Created(t) | TodoEvent::Changed(t) => {
            stored.tasks.insert(t.id.clone(), t.clone());
        }
        TodoEvent::Removed(id) => {
            stored.tasks.remove(id);
        }
        _ => return,
    }
    write_stored(live, &stored).await;
}

/// Hands the model the stored tasks (and the ids that went).
fn emit_stored<T: Transport + 'static>(live: &Live<T>, stored: &Stored, deleted: Vec<String>) {
    emit(
        live,
        TodoEvent::Synced {
            tasks: stored.tasks.values().cloned().collect(),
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
    let conv = map::conv_id(kind, id);
    if super::vanish::ensure(live, &conv).await != super::vanish::Time::Send {
        return Err(zalor_ui::i18n::t("err.ttl_unknown").to_owned());
    }
    if let Some(why) = super::e2ee::trust::held(live, &conv) {
        return Err(why.to_owned());
    }
    let sent = if kind == ThreadKind::User && super::e2ee::attach::is_peer(live, id) {
        return composer::send_text_e2ee(live, id, client_id, text).await;
    } else if kind == ThreadKind::Group && super::e2ee::attach::encrypted_group(live, id) {
        return super::e2ee::group::send_encrypted(live, id, client_id, text).await;
    } else if let Some(why) = super::e2ee::trust::plain_refusal(live, &conv) {
        return Err(why.to_owned());
    } else if kind == ThreadKind::Group {
        let call = SendGroupText {
            client_id,
            ttl: live.ttl_of(kind, id),
            ..SendGroupText::new(id, text)
        };
        live.api.call_api(&call, &live.codec).await
    } else {
        let call = SendText {
            client_id,
            ttl: live.ttl_of(kind, id),
            ..SendText::new(id, text)
        };
        live.api.call_api(&call, &live.codec).await
    };
    match sent {
        Ok(s) if !s.msg_id.is_empty() => Ok(MsgId::new(s.msg_id.as_str())),
        Ok(_) => Err(zalor_ui::i18n::t("err.no_message_id").to_owned()),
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
        schedule: new.schedule.as_ref().map(schedule_wire),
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
    remember(live, &event).await;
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
            let event = TodoEvent::Changed(task_of(&item, Some(&live.uid)));
            remember(live, &event).await;
            emit(live, event);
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
    fn an_edit_keeps_the_chat_and_the_reminder() {
        let t = item(&json!({"id": 1, "creator": "9", "dueDate": 500,
            "extra": {"toUid": "77", "isGroup": true},
            "schedule": {"startTime": 400, "repeat": "0 0 9 * * ? * | d 1", "endTime": -1}}));
        let task = task_of(&t, Some("9"));
        let back = item_of(&task);
        assert_eq!((back.to_uid.as_str(), back.is_group), ("77", true));
        assert_eq!(back.due_date, 500);
        assert_eq!(back.schedule, t.schedule);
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
