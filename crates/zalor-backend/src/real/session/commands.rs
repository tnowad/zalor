//! The UI's commands, one arm each.

use zalor_model::AccountsCommand;

use crate::real::{
    Arc, ClientEvent, Command, Live, Platform, Runner, ThreadKind, UserId, account_security,
    actions, attach, auto_reply, call, call_note_store, catalog, chat_list, composer, contacts,
    e2ee, emit_to, fetch_media, files, gallery, gif, group_admin, group_cache, group_create,
    group_invite, group_tools, link, load_conversations, load_group_history, load_synced_history,
    local_history, map, mark_group_read, my_profile, outbox, presence, privacy, read_local_photo,
    recent_store, social, t, todo, translate, vanish, voice_text, writing_store,
};

impl<P: Platform> Runner<P> {
    #[allow(clippy::too_many_lines)] // one arm per command
    pub(in crate::real) async fn command(&mut self, command: Command) {
        log::debug!("command: {command:?}");
        // Conversation ids repeat across accounts: a send, a read receipt or a draft asked for
        // before the model heard of the switch would reach the new account.
        if self.stale {
            self.stale = command != Command::Accounts(AccountsCommand::Switched);
            if self.stale {
                log::debug!("dropped: it was asked of the account before");
            }
            return;
        }
        let live = self.live.clone();
        if live
            .as_ref()
            .is_some_and(|l| e2ee::trust::refuse(l, &command))
        {
            return;
        }
        // Sends go through the queue.
        let command = match &live {
            Some(live) => match outbox::intercept(live, command) {
                Some(command) => command,
                None => return,
            },
            None => command,
        };
        match command {
            Command::StartQrLogin if live.is_some() => {
                log::info!("already signed in; not starting a QR login");
            }
            Command::StartQrLogin => self.start_qr(),
            Command::Password(c) => {
                if live.is_none() {
                    self.password(c);
                }
            }
            Command::CancelQrLogin => {
                self.password_login = None;
                if let Some(task) = self.login_task.take() {
                    task.abort();
                }
            }
            Command::Logout => self.logout().await,
            Command::DeleteImportedHistory => self.delete_imported_history().await,
            Command::Accounts(c) => self.accounts(c).await,
            Command::LogInAgain => self.log_in_again().await,
            Command::LoadConversations => {
                if let Some(live) = live {
                    tokio::spawn(files::announce_known(live.clone()));
                    tokio::spawn(load_conversations(live));
                }
            }
            Command::CheckGroups => {
                if let Some(live) = live {
                    tokio::spawn(async move { group_cache::check_if_not_due(&live).await });
                }
            }
            Command::LoadHistory {
                conv,
                before,
                limit,
            } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    if before.is_none() {
                        group_cache::opened(&live, &group);
                    }
                    tokio::spawn(load_group_history(live, conv, group, before, limit));
                }
                (Some(live), Some((ThreadKind::User, uid))) => {
                    let uid = uid.to_owned();
                    tokio::spawn(load_synced_history(live, conv, uid, before, limit));
                }
                (None, _) => self.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
                (_, None) => self.emit(ClientEvent::HistoryUnavailable {
                    conv,
                    reason: zalor_ui::i18n::t("err.unknown_conv").to_owned(),
                }),
            },
            Command::LoadTrimmedHistory {
                conv,
                before,
                down_to,
                limit,
            } => {
                if let Some(live) = live
                    && map::parse_conv(&conv).is_some()
                {
                    tokio::spawn(local_history::load_trimmed(
                        live, conv, before, down_to, limit,
                    ));
                } else {
                    self.emit(ClientEvent::HistoryUnavailable {
                        conv,
                        reason: zalor_ui::i18n::t("err.signed_out").to_owned(),
                    });
                }
            }
            Command::LoadHistoryUntil {
                conv,
                target,
                before,
            } => {
                if let Some(live) = live {
                    tokio::spawn(local_history::load_until(live, conv, target, before));
                } else {
                    // The log waits for an answer before it loads anything else.
                    self.emit(ClientEvent::HistoryLocated {
                        conv,
                        target,
                        found: None,
                    });
                }
            }
            Command::SearchHistory {
                conv,
                query,
                filter,
            } => {
                if let Some(live) = live {
                    let asked = live
                        .history_searches
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        + 1;
                    tokio::spawn(local_history::search(live, conv, query, filter, asked));
                }
            }
            Command::SendText {
                conv,
                local_id,
                text,
            } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    tokio::spawn(e2ee::group::send_text(live, conv, group, local_id, text));
                }
                (Some(live), Some((ThreadKind::User, peer))) => {
                    let peer = peer.to_owned();
                    tokio::spawn(e2ee::send_user_text(live, conv, peer, local_id, text));
                }
                (Some(_), None) => self.emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: zalor_ui::i18n::t("err.no_such_conv").to_owned(),
                }),
                (None, _) => self.emit(ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                }),
            },
            Command::MarkRead { conv, up_to } => match (live, map::parse_conv(&conv)) {
                (Some(live), Some((ThreadKind::Group, group))) => {
                    let group = group.to_owned();
                    tokio::spawn(mark_group_read(live, group, up_to));
                }
                (Some(live), Some((ThreadKind::User, peer))) => {
                    tokio::spawn(presence::mark_user_read(live, peer.to_owned(), up_to));
                }
                _ => log::debug!("no read receipt for {conv}"),
            },
            Command::SendTyping { conv } => {
                if let Some(live) = live {
                    tokio::spawn(presence::send_typing(live, conv));
                }
            }
            Command::LoadLastOnline { user } => {
                if let Some(live) = live {
                    tokio::spawn(presence::load_last_online(live, user));
                }
            }
            Command::FollowRedirect { url } => {
                if let Some(live) = live {
                    files::allow_redirect(&live, url);
                }
            }
            Command::FetchMedia { url } => match live {
                Some(live) => {
                    tokio::spawn(fetch_media(live, url));
                }
                None => self.emit(ClientEvent::MediaFailed {
                    url,
                    reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                }),
            },
            Command::ReadLocalPhoto { urls } => match live {
                Some(live) => {
                    tokio::spawn(read_local_photo(live, urls));
                }
                None => {
                    if let Some(asked) = urls.into_iter().next() {
                        self.emit(ClientEvent::LocalPhoto { asked, found: None });
                    }
                }
            },
            Command::FetchVideo { url } => match live {
                Some(live) => {
                    let task = files::fetch_video(live.clone(), self.platform.clone(), url.clone());
                    files::spawn_tracked(&url, files::fenced(live, url.clone(), task));
                }
                None => self.emit(ClientEvent::VideoFailed {
                    url,
                    reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                }),
            },
            Command::CancelDownload { url } => {
                if let Some(live) = live {
                    files::cancel(&live, url);
                }
            }
            Command::OpenFile { url, name } => self.download(live, url, name, true),
            Command::SaveFile { url, name } => self.download(live, url, name, false),
            Command::KeepFile { url, name } => match live {
                Some(live) => files::autodl::keep(&live, url, name),
                None => self.emit(ClientEvent::FileKept { url, path: None }),
            },
            c @ (Command::React { .. }
            | Command::LoadPins { .. }
            | Command::Pin { .. }
            | Command::Unpin { .. }
            | Command::PinToTop { .. }) => match live {
                Some(live) => social::command(live, c),
                None => self.emit(social::signed_out(c)),
            },
            Command::SyncFromPhone => self.start_sync(),
            Command::Reconnect => self.reconnect_now(),
            Command::NetworkChanged => self.network_changed(),
            Command::CancelSync => {
                if let Some(cancel) = &self.sync_cancel {
                    let _ = cancel.send(true);
                }
            }
            c @ (Command::StartCall { .. }
            | Command::AnswerCall
            | Command::DeclineCall
            | Command::HangUpCall
            | Command::SetCallMuted { .. }
            | Command::SetCallCamera { .. }
            | Command::Call(_)) => self.call_command(c),
            Command::Attach(zalor_model::AttachCommand::Cancel { .. }) if live.is_none() => {
                self.emit(ClientEvent::Error {
                    message: t("outbox.signed_out").into(),
                });
            }
            Command::Attach(c) => match live {
                Some(live) => attach::command(&live, c),
                None => attach::refuse(&self.events, c, "not signed in"),
            },
            Command::CreateGroup(group) => match live {
                Some(live) => group_create::command(live, group),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Invite(c) => match live {
                Some(live) => group_invite::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Link(c) => link::command(live, |e| emit_to(&self.events, e), c),
            Command::Gif(c) => gif::command(live, |e| emit_to(&self.events, e), c),
            Command::Catalog(c) => match live {
                Some(live) => catalog::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::MyProfile(c) => match live {
                Some(live) => my_profile::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::Contacts(c) => match live {
                Some(live) => contacts::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::Todo(c) => match live {
                Some(live) => todo::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::AutoReply(c) => match live {
                Some(live) => auto_reply::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::VoiceToText { url } => match live {
                Some(live) => voice_text::request(live, url),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::AcknowledgeSecurity { conv, off } => {
                if let Some(live) = live {
                    e2ee::trust::acknowledge(&live, &conv, off);
                }
            }
            Command::E2eeSetup(c) => match live {
                Some(live) => e2ee::setup::command(live, c),
                // Still signing in: nothing is sent, and the dialog that waits is told.
                None => self.emit(ClientEvent::E2eeSetup(zalor_model::e2ee::E2eeSetup {
                    keys: zalor_model::e2ee::SetupKeys::Unknown,
                    step: zalor_model::e2ee::SetupStep::Failed(
                        zalor_model::e2ee::SetupProblem::Offline,
                    ),
                })),
            },
            Command::DisableE2ee(conv) => {
                if let Some(live) = live {
                    e2ee::off::command(live, conv);
                }
            }
            // Asked while a stored session is still signing in: the dialog that waits is told.
            Command::Vanish(zalor_model::vanish::VanishCommand::LoadSharing) if live.is_none() => {
                self.emit(ClientEvent::Sharing(
                    zalor_model::sharing::SharingEvent::Failed,
                ));
            }
            Command::Vanish(c) => match live {
                Some(live) => vanish::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::Translate(c) => match live {
                Some(live) => translate::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::Security(c) => match live {
                Some(live) => account_security::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::Privacy(c) => match live {
                Some(live) => privacy::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::GroupTools(c) => match live {
                Some(live) => group_tools::command(live, c),
                None => self.emit(ClientEvent::Error {
                    message: t("sync.not_signed_in").into(),
                }),
            },
            Command::GroupAdmin(c) => match live {
                Some(live) => group_admin::command(live, c),
                None => self.emit(group_admin::signed_out(&c)),
            },
            Command::List(c) => match live {
                Some(live) => {
                    let call = chat_list::command(&live, c);
                    self.list_calls.retain(|t| !t.is_finished());
                    self.list_calls.push(call);
                }
                None => self.emit(ClientEvent::Error {
                    message: zalor_ui::i18n::t("err.signed_out").to_owned(),
                }),
            },
            Command::SaveDraft { conv, draft } => {
                if let Some(live) = live {
                    let found = live
                        .drafts
                        .set(live.sync_root.clone(), &live.uid, &conv, draft);
                    live.drafts_recovered(found);
                }
            }
            Command::DropOlderDraft { conv } => {
                if let Some(live) = live {
                    let found = live
                        .drafts
                        .drop_older(live.sync_root.clone(), &live.uid, &conv);
                    live.drafts_recovered(found);
                }
            }
            Command::SaveWriting { data, seq } => {
                if let Some(live) = live {
                    let ok = if let Some(root) = live.sync_root.clone() {
                        let writer = live.writing_writer.clone();
                        let (ticket, uid) = (writer.ticket(), live.uid.clone());
                        // Awaited: what follows may count on it being on disk.
                        tokio::task::spawn_blocking(move || {
                            let mut written = false;
                            writer.run(ticket, || {
                                written = writing_store::save(&root, &uid, &data);
                            });
                            written
                        })
                        .await
                        .unwrap_or(false)
                    } else {
                        true
                    };
                    let at = map::now();
                    live.emit(ClientEvent::WritingSaved { seq, ok, at });
                }
            }
            Command::SaveRecentSearches(list) => {
                if let Some(live) = live
                    && let Some(root) = live.sync_root.clone()
                {
                    // One small write, awaited so that they land in order.
                    let uid = live.uid.clone();
                    let written = tokio::task::spawn_blocking(move || {
                        recent_store::save(&root, &uid, &list);
                    })
                    .await;
                    if let Err(e) = written {
                        log::warn!("the recent searches were not written: {e}");
                    }
                }
            }
            Command::SaveSearchWords(words) => {
                if let Some(live) = live
                    && let Some(root) = live.sync_root.clone()
                {
                    let uid = live.uid.clone();
                    let written = tokio::task::spawn_blocking(move || {
                        recent_store::save_words(&root, &uid, &words);
                    })
                    .await;
                    if let Err(e) = written {
                        log::warn!("the search keywords were not written: {e}");
                    }
                }
            }
            Command::Shutdown | Command::Outbox(zalor_model::outbox::OutboxCommand::Hold) => {}
            // Signed out: the queue waits on disk. What was asked of it is not done, and the
            // message stays in view to ask again.
            Command::Outbox(_) => self.emit(ClientEvent::Error {
                message: t("outbox.signed_out").into(),
            }),
            Command::Gallery(command) => {
                if let Some(live) = live {
                    gallery::command(live, command);
                }
            }
            c @ (Command::Forward { .. }
            | Command::ForwardMany { .. }
            | Command::Recall { .. }
            | Command::DeleteMessage { .. }
            | Command::AddMembers { .. }) => match live {
                Some(live) => actions::command(live, c),
                None => self.emit(actions::signed_out(c)),
            },
            c @ (Command::SendRich { .. }
            | Command::SendUrgent { .. }
            | Command::SendSticker { .. }
            | Command::LoadGroupMembers { .. }
            | Command::LoadStickerPacks
            | Command::SetFavoriteStickers(_)
            | Command::LoadStickerStore
            | Command::EditStickerPacks(_)
            | Command::LoadStickers { .. }
            | Command::SearchStickers { .. }
            | Command::LoadSticker { .. }
            | Command::LoadStickerPackInfo { .. }
            | Command::LoadSuggestKeywords
            | Command::SuggestStickers { .. }
            | Command::LoadQuickMessages
            | Command::MyStickers(_)
            | Command::SaveQuickMessage { .. }
            | Command::DeleteQuickMessage { .. }) => {
                composer::command(live, |e| emit_to(&self.events, e), c);
            }
        }
    }

    /// [`Command::OpenFile`] (`open`) and [`Command::SaveFile`].
    pub(in crate::real) fn download(
        &self,
        live: Option<Arc<Live<P::Transport>>>,
        url: String,
        name: String,
        open: bool,
    ) {
        match live {
            Some(live) => {
                let task =
                    files::download(live.clone(), self.platform.clone(), url.clone(), name, open);
                files::spawn_tracked(&url, files::fenced(live, url.clone(), task));
            }
            None => self.emit(ClientEvent::FileFailed {
                url,
                reason: zalor_ui::i18n::t("err.not_signed_in").to_owned(),
            }),
        }
    }

    /// The call commands of [`Self::command`].
    pub(in crate::real) fn call_command(&mut self, command: Command) {
        match command {
            Command::StartCall { conv, peer, video } => {
                let input = call::CallInput::Dial {
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                };
                if !self.call_input(input) {
                    self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer,
                        outgoing: true,
                        video,
                        outcome: zalor_model::CallOutcome::Failed(
                            zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                        ),
                        duration_s: 0,
                        ts: map::now(),
                    });
                }
            }
            Command::AnswerCall => {
                self.call_input(call::CallInput::Answer);
            }
            Command::DeclineCall => {
                self.call_input(call::CallInput::Decline);
            }
            Command::HangUpCall => {
                self.call_input(call::CallInput::HangUp);
            }
            Command::SetCallMuted { muted } => {
                self.call_input(call::CallInput::Mute(muted));
            }
            Command::SetCallCamera { on } => {
                self.call_input(call::CallInput::Camera(on));
            }
            Command::Call(c) => self.group_call_command(c),
            _ => {}
        }
    }

    /// Group calls and screen sharing ([`zalor_model::CallCommand`], `real/call/group/`).
    pub(in crate::real) fn group_call_command(&mut self, command: zalor_model::CallCommand) {
        use zalor_model::CallCommand;
        match command {
            CallCommand::StartGroupCall {
                conv,
                video,
                invitees,
            } => {
                let group = map::parse_conv(&conv)
                    .filter(|(k, _)| *k == ThreadKind::Group)
                    .map(|(_, g)| g.to_owned());
                match (self.live.clone(), self.calls.clone(), group) {
                    (Some(live), Some(calls), Some(group)) => {
                        tokio::spawn(call::prepare_group_dial(
                            live, conv, group, video, invitees, calls,
                        ));
                    }
                    _ => self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer: UserId::new(""),
                        outgoing: true,
                        video,
                        outcome: zalor_model::CallOutcome::Failed(
                            zalor_ui::i18n::t("err.not_signed_in").to_owned(),
                        ),
                        duration_s: 0,
                        ts: map::now(),
                    }),
                }
            }
            CallCommand::JoinGroupCall { call_id, video } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Join {
                    call_id,
                    video,
                }));
            }
            CallCommand::SilenceMember { uid, on } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Silence {
                    uid,
                    on,
                }));
            }
            CallCommand::Hold { on } => {
                self.call_input(call::CallInput::Hold(on));
            }
            CallCommand::BoostVolume => {
                self.call_input(call::CallInput::BoostVolume);
            }
            CallCommand::TestCamera { on } => {
                self.call_input(call::CallInput::TestCamera(on));
            }
            CallCommand::Deafen { on } => {
                self.call_input(call::CallInput::Deafen(on));
            }
            CallCommand::Volume { uid, percent } => {
                self.call_input(call::CallInput::Volume { uid, percent });
            }
            CallCommand::Talk { on } => {
                self.call_input(call::CallInput::Talk(on));
            }
            CallCommand::ResumeSound => {
                self.call_input(call::CallInput::ResumeSound);
            }
            CallCommand::PauseShare { on } => {
                self.call_input(call::CallInput::PauseShare(on));
            }
            CallCommand::TileWidths(widths) => {
                self.call_input(call::CallInput::TileWidths(widths));
            }
            CallCommand::SaveNotes(notes) => {
                if let Some(live) = &self.live
                    && let Some(root) = live.sync_root.clone()
                {
                    // Written here and now, so that they land in order and before a sign-out.
                    let uid = live.uid.clone();
                    let _ = live
                        .fence
                        .write(|| call_note_store::save(&root, &uid, &notes));
                }
            }
            CallCommand::ShareScreen { source } => {
                self.call_input(call::CallInput::ShareScreen(source));
            }
            CallCommand::InviteToGroupCall { invitees } => {
                self.call_input(call::CallInput::Group(call::GroupInput::Invite {
                    invitees,
                }));
            }
        }
    }
}
