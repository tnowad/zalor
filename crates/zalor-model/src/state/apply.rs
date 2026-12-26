//! The reducer: each [`ClientEvent`] to its handler, and clearing an account's data.

use super::{Presence, QrLogin, QrPhase, Session, State};
use crate::compose::ComposerData;
use crate::domain::ConnectionState;
use crate::event::{ClientEvent, Command};

impl State {
    // ---- reducer (client -> model) -----------------------------------------------------------

    /// Applies one client event. Returns follow-up commands the UI should dispatch (for example
    /// loading conversations after login, or a read receipt for a message arriving in the open
    /// conversation).
    #[allow(clippy::too_many_lines)] // one arm per event kind
    pub fn apply(&mut self, event: ClientEvent) -> Vec<Command> {
        let mut follow_ups = Vec::new();
        self.end_upload(&event);
        if Self::is_cached(&event) {
            self.mark_changed();
        }
        match event {
            ClientEvent::QrReady { image, expires_at } => {
                self.qr_generation += 1;
                self.session = Session::QrLogin(QrLogin {
                    generation: self.qr_generation,
                    image: Some(image),
                    phase: QrPhase::Waiting { expires_at },
                });
            }
            ClientEvent::QrScanned {
                display_name,
                avatar_url,
            } => self.set_qr_phase(QrPhase::Scanned {
                display_name,
                avatar_url,
            }),
            ClientEvent::QrExpired => self.set_qr_phase(QrPhase::Expired),
            ClientEvent::SaveMark(mark) => {
                if self.keeps_save_marks {
                    self.save_marks.push(mark);
                    // Nothing to write, but the writer has a mark to call.
                    self.wake_writer();
                }
            }
            ClientEvent::LoginFailed { reason } => {
                if let Session::QrLogin(qr) = &mut self.session {
                    qr.phase = QrPhase::Failed { reason };
                } else {
                    self.last_error = Some(crate::system_line::plain(&reason));
                }
            }
            ClientEvent::Restored(snapshot) => {
                self.without_history(|state| state.restore(*snapshot));
            }
            ClientEvent::LoggedIn(account) => {
                self.password_form = None;
                if self
                    .account()
                    .or(self.kept_account.as_ref())
                    .is_some_and(|a| a.user_id != account.user_id)
                {
                    self.clear_account_data();
                }
                self.kept_account = None;
                if self.signed_out.as_ref() == Some(&account.user_id) {
                    self.signed_out = None;
                }
                self.session_expired = false;
                self.session = Session::SignedIn(account);
                self.terminated = None;
                follow_ups.push(Command::LoadConversations);
            }
            ClientEvent::Accounts(accounts) => self.other_accounts = accounts,
            ClientEvent::AccountSwitched { next, cache } => {
                self.switch_accounts(next, cache);
                follow_ups.push(Command::Accounts(crate::AccountsCommand::Switched));
            }
            ClientEvent::AccountKept => self.switching = false,
            ClientEvent::LoggedOut { reason } => {
                if let Some(account) = self.account().or(self.kept_account.as_ref()) {
                    self.signed_out = Some(account.user_id.clone());
                }
                self.end_sign_in(reason);
            }
            ClientEvent::SessionUnavailable { reason } => self.end_sign_in(reason),
            ClientEvent::SessionExpired => {
                self.connection = ConnectionState::Offline;
                self.terminated = None;
                self.last_error = None;
                self.sync = None;
                self.call = None;
                self.session_expired = true;
            }
            ClientEvent::Connection(state) => {
                if state != ConnectionState::Offline {
                    self.terminated = None;
                }
                self.connection = state;
                self.connection_reported = true;
            }
            ClientEvent::Outbox(entries) => self.outbox_changed(entries),
            ClientEvent::OutboxTaken { local_id, taken } => self.outbox_taken(local_id, taken),
            ClientEvent::OutboxRemoved { local_id, removed } => {
                self.outbox_removed(local_id, removed);
            }
            ClientEvent::LocalIdChanged { conv, from, to } => {
                self.local_id_changed(&conv, from, to);
            }
            ClientEvent::OutboxNotSaved => self.outbox_not_saved(),
            ClientEvent::OutboxOtherNotTold => self.outbox_other_not_told(),
            ClientEvent::ProfilesLoaded(profiles) => {
                for p in profiles {
                    self.put_profile(p, true);
                }
            }
            ClientEvent::ConversationsLoaded(list) => {
                self.verify_restored_windows(&list);
                self.merge_conversations(list);
                self.show_outbox();
            }
            ClientEvent::GroupsListed { groups, fresh } => {
                if fresh {
                    self.planner_groups(groups);
                } else if self.groups_listed.is_none() && self.planner_has_groups() {
                    follow_ups.push(Command::CheckGroups);
                }
            }
            ClientEvent::GroupTopMembers(groups) => self.set_top_members(groups),
            ClientEvent::MessageDeleted { conv, msg } => {
                self.drop_star(&conv, &msg);
                self.message_deleted(&conv, &msg);
                self.expired_in.insert(conv);
            }
            ClientEvent::Forwarded { sent, failed } => self.forwarded(&sent, &failed),
            ClientEvent::CaptionFailed { reason } => self.caption_failed(&reason),
            ClientEvent::DeleteFailed { reason, .. } => self.set_outside_error(reason),
            ClientEvent::RecallFailed { code, reason, .. } => self.recall_failed(code, &reason),
            ClientEvent::MembersAdded {
                conv,
                added,
                refused,
            } => self.members_added(&conv, &added, &refused),
            ClientEvent::Invite(event) => self.apply_invite(event),
            ClientEvent::ConversationsDiscovered(list) => self.discover_conversations(list),
            ClientEvent::SyncProgress(status) => {
                self.find_again();
                self.sync = Some(status);
            }
            ClientEvent::HistoryLoaded {
                conv,
                messages,
                has_older,
            } => self.history_loaded(&conv, messages, has_older),
            ClientEvent::LocalHistoryLoaded {
                conv,
                messages,
                has_older,
            } => self.without_history(|state| state.history_loaded(&conv, messages, has_older)),
            ClientEvent::HistoryEmptyBefore { conv, before } => {
                self.history_empty_before(&conv, &before);
            }
            ClientEvent::HistorySearched {
                conv,
                query,
                filter,
                hits,
            } => self.history_searched(&conv, &query, &filter, hits),
            ClientEvent::HistoryLocated {
                conv,
                target,
                found,
            } => self.history_was_located(conv, target, found),
            ClientEvent::CloudPageLoaded {
                conv,
                before,
                ids,
                has_more,
                at,
            } => self.cloud_page_loaded(&conv, before.as_ref(), &ids, has_more, at),
            ClientEvent::CloudSegmentsReset(convs) => {
                for conv in &convs {
                    self.segments.reset_old(conv);
                }
            }
            ClientEvent::MessageReceived { conv, message } => {
                follow_ups = self.message_received(conv, message);
            }
            ClientEvent::SendAcked {
                conv,
                local_id,
                server_id,
                ts,
            } => self.reconcile(&conv, local_id, server_id, ts),
            ClientEvent::SendFailed {
                conv,
                local_id,
                reason,
            } => self.send_failed(&conv, local_id, reason),
            event @ (ClientEvent::ReactionChanged { .. }
            | ClientEvent::ReactionFailed { .. }
            | ClientEvent::PinsLoaded { .. }
            | ClientEvent::PinAdded { .. }
            | ClientEvent::PinRemoved { .. }
            | ClientEvent::PinFailed { .. }) => self.apply_social(event),
            ClientEvent::Receipt { conv, msg, seen } => self.receipt(&conv, &msg, seen),
            ClientEvent::Typing {
                conv,
                user,
                activity,
                client_id,
                at,
                on_pc,
            } => self.typing_started(&conv, user, activity, client_id, at, on_pc),
            ClientEvent::TypingStopped {
                conv,
                user,
                client_id,
            } => self.typing_stopped(&conv, &user, client_id.as_deref()),
            ClientEvent::SeenBy { conv, msg, users } => self.seen_recorded(&conv, &msg, &users),
            ClientEvent::LastOnline { users } => self.last_online_loaded(&users),
            ClientEvent::UnreadCleared { conv } => self.unread_cleared(&conv),
            ClientEvent::HistoryUnavailable { conv, reason } => {
                self.history_unavailable(conv, crate::system_line::plain(&reason));
            }
            ClientEvent::Terminated { reason } => {
                self.set_terminated(crate::system_line::plain(&reason));
            }
            ClientEvent::Error { message } => self.set_outside_error(message),
            event @ (ClientEvent::MediaLoaded { .. }
            | ClientEvent::MediaFailed { .. }
            | ClientEvent::FileDownloaded { .. }
            | ClientEvent::FilesOnDevice { .. }
            | ClientEvent::FileFailed { .. }) => self.apply_media(event),
            ClientEvent::FileKept { url, path } => self.file_kept(url, path),
            ClientEvent::LocalPhoto { asked, found } => self.local_photo_read(asked, found),
            ClientEvent::MediaMoved { url, host } => {
                self.moved.insert(url, host);
            }
            event @ (ClientEvent::FileProgress { .. }
            | ClientEvent::MediaProgress { .. }
            | ClientEvent::FileCancelled { .. }) => self.apply_transfer(event),
            ClientEvent::VoiceText { url, state } => self.set_voice_text(url, state),
            event @ (ClientEvent::VideoProgress { .. }
            | ClientEvent::VideoReady { .. }
            | ClientEvent::VideoFailed { .. }) => self.apply_video(event),
            ClientEvent::MessageRecalled { conv, msg } => {
                self.drop_star(&conv, &msg);
                self.message_recalled(&conv, &msg);
                self.planned_recalled(&conv, &msg);
                self.expired_in.insert(conv);
            }
            ClientEvent::WritingSaved { seq, ok, at } => self.writing_saved(seq, ok, at),
            ClientEvent::MessageUnreadable { conv, msg, raw } => {
                self.reject(super::Rejected::Unparsed { conv, msg, raw });
            }
            ClientEvent::NoticeUpdated { conv, msg, text } => {
                self.notice_updated(&conv, &msg, text);
            }
            ClientEvent::MessageRevealed { conv, msg, body } => {
                self.message_revealed(&conv, &msg, body);
            }
            event @ (ClientEvent::CallStarted { .. }
            | ClientEvent::CallIncoming { .. }
            | ClientEvent::CallPhase { .. }
            | ClientEvent::CallPeerMuted { .. }
            | ClientEvent::CallPeerCamera { .. }
            | ClientEvent::CallEnded { .. }) => self.apply_call(event),
            ClientEvent::CallUpdate(update) => self.apply_call_update(update),
            event @ (ClientEvent::GroupMembersLoaded { .. }
            | ClientEvent::StickerPacksLoaded(_)
            | ClientEvent::StickersLoaded { .. }
            | ClientEvent::StickerSearchLoaded { .. }
            | ClientEvent::StickerLoaded(_)
            | ClientEvent::StickerPackLoaded(_)
            | ClientEvent::SuggestKeywordsLoaded { .. }
            | ClientEvent::StickerSuggestionsLoaded { .. }
            | ClientEvent::RecentStickersLoaded(_)
            | ClientEvent::FavoriteStickersLoaded(_)
            | ClientEvent::StickerStoreLoaded(_)
            | ClientEvent::MyStickersLoaded(_)
            | ClientEvent::QuickMessagesLoaded(_)
            | ClientEvent::QuickMessageChanged { .. }
            | ClientEvent::DraftsLoaded(_)
            | ClientEvent::DraftsRecovered(_)
            | ClientEvent::AtRest(_)
            | ClientEvent::WritingLoaded(_)
            | ClientEvent::RecentSearchesLoaded(_)
            | ClientEvent::SearchWordsLoaded(_)
            | ClientEvent::ComposerLoadFailed { .. }) => self.apply_composer(event),
            ClientEvent::Attach(event) => self.apply_attach(event),
            ClientEvent::Link(event) => self.apply_link(event),
            ClientEvent::Gif(event) => self.gifs.apply(event),
            ClientEvent::Catalog(event) => self.catalogs.apply(event),
            ClientEvent::GroupTools(event) => {
                self.planner_observe(&event);
                self.group_tools.apply(event);
            }
            ClientEvent::GroupAdmin(event) => self.apply_group_admin(event),
            ClientEvent::Contacts(event) => self.apply_contacts(event),
            ClientEvent::Privacy(event) => self.privacy.apply(event),
            ClientEvent::Security(event) => self.apply_security(event),
            ClientEvent::Translate(event) => self.translator.apply(event),
            ClientEvent::Maintenance(m) => self.maintenance = m,
            ClientEvent::Todo(event) => self.apply_todo(event),
            ClientEvent::AutoReply(event) => self.auto_replies.apply(event),
            ClientEvent::Vanish(event) => self.apply_vanish(event),
            ClientEvent::Gallery(event) => self.apply_gallery(event),
            ClientEvent::Sharing(event) => self.apply_sharing(event),
            ClientEvent::UrgencyConfig(config) => self.urgency.config = config,
            ClientEvent::MyProfile(event) => self.apply_my_profile(event),
            ClientEvent::E2eeDowngradeOffer { conv } => self.e2ee_offer = Some(conv),
            ClientEvent::E2eeSetup(setup) => self.e2ee_setup = setup,
            ClientEvent::Unencrypted { msgs } => self.mark_unencrypted(msgs),
            ClientEvent::E2eeNotice { conv, notice } => self.set_security_notice(conv, notice),
            ClientEvent::Password(event) => self.apply_password(event),
            ClientEvent::E2eeStatus { conv, status } => match status {
                Some(status) => {
                    self.e2ee.insert(conv, status);
                }
                None => {
                    self.e2ee.remove(&conv);
                }
            },
            ClientEvent::E2eeListed { peers, groups } => self.e2ee_listed = (peers, groups),
            ClientEvent::EmojiSheetLoaded(sheet) => self.emoji_sheet = Some(sheet),
            ClientEvent::List(event) => self.apply_list(event),
            ClientEvent::GroupCreated { conversation, open } => {
                let id = conversation.id.clone();
                self.merge_conversations(vec![conversation]);
                if open {
                    follow_ups.extend(self.open_conversation(&id));
                }
            }
        }
        // Stops made by this event are saved, and what waited for it goes on.
        follow_ups.extend(self.writing_advance());
        follow_ups
    }

    /// The connection ended for good (`ClientEvent::Terminated`).
    pub(super) fn set_terminated(&mut self, reason: String) {
        self.connection = ConnectionState::Offline;
        self.terminated = Some(reason.clone());
        self.last_error = Some(reason);
    }

    // ---- event handlers ----------------------------------------------------------------------

    pub(super) fn set_qr_phase(&mut self, phase: QrPhase) {
        if let Session::QrLogin(qr) = &mut self.session {
            qr.phase = phase;
        }
    }

    /// Back to signed out, with nothing of the account left in the model (its files are not
    /// this function's business).
    pub(crate) fn end_sign_in(&mut self, reason: Option<String>) {
        self.clear_account_data();
        self.sync = None;
        self.call = None;
        self.call_problem = None;
        self.redial = None;
        self.member_outcomes = None;
        self.volume_offer = None;
        self.desk = super::call_desk::CallDesk::default();
        self.rung.clear();
        self.session = Session::SignedOut;
        self.password_form = None;
        self.connection = ConnectionState::Offline;
        self.terminated = None;
        self.session_expired = false;
        self.kept_account = None;
        // It may quote the server's words: never a kept line.
        self.last_error = reason.map(|r| crate::system_line::plain(&r));
    }

    pub(super) fn clear_account_data(&mut self) {
        self.data_epoch += 1;
        self.expired_in.clear();
        self.forget_e2ee();
        self.withdrawn.clear();
        // What the account's marks cover goes with it: never acknowledged.
        self.save_marks.clear();
        self.clear_history_log();
        self.history_queries = super::history_query::HistoryQueries::default();
        self.reaction_bursts = crate::reactions::ReactionBursts::default();
        // The device's setting stays; what was read is the account's.
        let (on, erase) = (self.photo_texts.on, self.photo_texts.erase);
        self.photo_texts = super::photo_text::PhotoTexts::default();
        self.photo_texts.on = on;
        self.photo_texts.erase = erase;
        self.recalled_early.clear();
        self.live_ends.clear();
        self.rejected.clear();
        self.unshown = super::guard::Unshown::default();
        self.pins.clear();
        self.notes.clear();
        // These are merged with what the next account has stored, not replaced by it.
        self.drafts = crate::drafts::Drafts::default();
        self.writing = crate::writing::Writing::default();
        self.outbox = crate::outbox::Outbox::default();
        self.recent_searches.clear();
        self.search_words = crate::recent_search::SearchWords::default();
        self.stars = crate::starred::StarStore::default();
        self.organizer = crate::organizer::Organizer::default();
        self.groups_listed = None;
        self.arrangement = crate::organizer::arrange::Arrangement::default();
        self.notices = crate::notices::NoticeStore::default();
        self.pending_reactions.clear();
        self.conversations.clear();
        self.order.clear();
        self.sort_keys.clear();
        self.windows.clear();
        self.segments = crate::segments::SegmentLog::default();
        self.profiles.clear();
        self.media.clear();
        self.downloads.clear();
        self.transfers.clear();
        self.cancelled.clear();
        self.downloaded.clear();
        self.videos.clear();
        self.moved.clear();
        self.info = None;
        self.composer = ComposerData::default();
        self.pending_quotes.clear();
        self.pending_stickers.clear();
        self.pending_sends.clear();
        self.link_previews.clear();
        self.gifs.clear();
        self.catalogs.clear();
        self.uploads.clear();
        self.group_tools.clear();
        self.group_admin = crate::group_admin::GroupAdmin::default();
        self.invites = crate::group_invite::Invites::default();
        self.contacts.clear();
        self.privacy.clear();
        self.security = crate::account_security::Security::default();
        self.translator.clear();
        self.maintenance = crate::maintenance::Maintenance::default();
        self.todo.clear();
        self.vanish.clear();
        self.sharing_blocked.clear();
        self.sharing_read = None;
        self.gallery = crate::gallery::Gallery::default();
        self.e2ee_listed = (false, false);
        self.urgency = crate::urgency::Urgencies::default();
        self.my_profile.clear();
        // Conversation ids repeat across accounts (a friend or a group of both).
        self.auto_replies = crate::auto_reply::AutoReplies::default();
        self.busy = crate::busy::BusyStats::default();
        self.e2ee.clear();
        self.e2ee_offer = None;
        self.e2ee_notices.clear();
        self.unencrypted.clear();
        self.voice_texts.clear();
        self.ongoing_calls.clear();
        self.shown_apart.clear();
        self.expired.clear();
        self.keep_failed.clear();
        self.e2ee_setup = crate::e2ee::E2eeSetup::default();
        self.banks.clear();
        self.quick = crate::quick::QuickManage::default();
        self.active = None;
        self.watched = None;
        self.opened_lately.clear();
        self.trimmed_calls.clear();
        self.trimmed_reacted.clear();
        self.opened_unseen = None;
        self.unread_marks.clear();
        self.presence = Presence::default();
        self.clear_list_meta();
    }

    /// Whether `event` changes something a [`Snapshot`] holds.
    pub(super) fn is_cached(event: &ClientEvent) -> bool {
        !matches!(
            event,
            ClientEvent::Connection(_)
                | ClientEvent::SaveMark(_)
                | ClientEvent::SyncProgress(_)
                | ClientEvent::MediaLoaded { .. }
                | ClientEvent::MediaFailed { .. }
                | ClientEvent::MediaMoved { .. }
                | ClientEvent::LocalPhoto { .. }
                | ClientEvent::MediaProgress { .. }
                | ClientEvent::FileProgress { .. }
                | ClientEvent::FileCancelled { .. }
                | ClientEvent::QrReady { .. }
                | ClientEvent::QrScanned { .. }
                | ClientEvent::QrExpired
                | ClientEvent::SessionExpired
                | ClientEvent::Error { .. }
                // Presence is ephemeral and never stored; the emoji sheet and the live call
                // state are not in a snapshot either.
                | ClientEvent::Typing { .. }
                | ClientEvent::TypingStopped { .. }
                | ClientEvent::SeenBy { .. }
                | ClientEvent::LastOnline { .. }
                | ClientEvent::Contacts(_)
                | ClientEvent::Link(_)
                | ClientEvent::Privacy(_)
                | ClientEvent::Gallery(_)
                | ClientEvent::Security(_)
                | ClientEvent::Translate(_)
                | ClientEvent::Maintenance(_)
                | ClientEvent::Todo(_)
                | ClientEvent::AutoReply(_)
                | ClientEvent::MyProfile(_)
                | ClientEvent::EmojiSheetLoaded { .. }
                | ClientEvent::QuickMessageChanged { .. }
                | ClientEvent::Outbox(_)
                | ClientEvent::OutboxTaken { .. }
                | ClientEvent::OutboxRemoved { .. }
                | ClientEvent::LocalIdChanged { .. }
                | ClientEvent::OutboxNotSaved
                | ClientEvent::OutboxOtherNotTold
                | ClientEvent::DraftsLoaded(_)
            | ClientEvent::DraftsRecovered(_)
            | ClientEvent::AtRest(_)
                | ClientEvent::WritingLoaded(_)
                | ClientEvent::WritingSaved { .. }
                | ClientEvent::RecentSearchesLoaded(_)
                | ClientEvent::SearchWordsLoaded(_)
                | ClientEvent::CallPhase { .. }
                | ClientEvent::CallPeerMuted { .. }
                | ClientEvent::CallPeerCamera { .. }
                | ClientEvent::E2eeStatus { .. }
                | ClientEvent::E2eeListed { .. }
                | ClientEvent::E2eeDowngradeOffer { .. }
                | ClientEvent::E2eeNotice { .. }
                | ClientEvent::E2eeSetup(_)
                | ClientEvent::Password(_)
                | ClientEvent::CallUpdate(_)
        )
    }
}
