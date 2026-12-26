# Every request zalor can send

Audit of 2026-12-25 against the Zalo PC bundle 26.12 (`compact-app-pc.6e40982504e66f1664fe.js`,
`docs/re/README.md` says how to get it) and the notes in this folder. Nothing was sent to Zalo
for it. The bundle was compared by reading the code that builds each request; answers were not
compared, because none of the unverified ones has been seen.

- **Enc**: `S` = the parameters as one `params` value, AES with the session key (`zpw_enk`),
  plus `zpw_ver` and `zpw_type` in the query. `P` = `ParamCipher` (before a session exists).
  GET puts `params` in the query, POST in the form body.
- **Sure**: `captured` = the web client was seen sending it (`web-api-catalog.md`, `web-1`);
  zalor's own request has still not been tried live unless `live-checks.md` says so.
  `bundle` = path and parameters read from the PC bundle or these notes. No path is a guess.
- **When it fails** is what the user sees. Apart from signing in, ordinary chats wait only for the
  hidden-chat list (no chat is shown until it is known) and, a few seconds, for the disappearing
  times.

The tables are in the order of daily use.

## Sending text

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `SendText` | send in a 1-1 chat | POST Chat `/api/message/sms` ?nretry | `message,clientId,imei,ttl,toid` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendUserStyled` | styled or urgent 1-1 text | POST Chat `/api/message/sms` ?nretry | `message,clientId,imei,ttl,toid,textProperties` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendUserQuote` | reply in a 1-1 chat | POST Chat `/api/message/quote` ?nretry | `toid,message,clientId,qmsgOwner,qmsgId,qmsgCliId,qmsgType,qmsgTs,qmsg,imei[,qmsgAttach,textProperties,ttl]` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupText` | send in a group | POST Group `/api/group/sendmsg` ?nretry | `message,clientId,imei,ttl,visibility,grid` | S | captured | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupStyled` | styled or urgent group text | POST Group `/api/group/sendmsg` ?nretry | `message,clientId,imei,ttl,visibility,grid,textProperties` | S | captured | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupQuote` | reply in a group | POST Group `/api/group/quote` ?nretry | `grid,message,clientId,language,qmsgOwner,qmsgId,qmsgCliId,qmsgType,qmsg,qmsgTs,visibility[,qmsgAttach,textProperties,mentionInfo,ttl]` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupMention` | group text with @ | POST Group `/api/group/mention` ?nretry | `grid,message,clientId,mentionInfo,language,visibility,ttl[,textProperties]` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `ParseLink` | a link typed (preview on) | GET File `/api/message/parselink` | `link,version,imei` | S | bundle | no preview; the text still goes |
| `SendUserLink` | send with a preview, 1-1 | POST Chat `/api/message/link` ?nretry | `msg,href,src,title,desc,language,thumb,type,media,ttl,toId,clientId,mentionInfo ""` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupLink` | send with a preview, group | POST Group `/api/group/sendlink` ?nretry | `msg,href,src,title,desc,language,thumb,type,media,ttl,grid,clientId,mentionInfo,imei` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |

## Photos, files, voice, video

Uploads go in chunks of 256,000 bytes, one after another, as multipart field `chunkContent`
with `type=2` (person) or `11` (group). At most 300 MB a file, 9 files a send. A lost last
chunk is replayed once after 30 s. A send that fails stays in the queue as under "Sending text".

| Request | Trigger | Path (File domain) | Parameters, in order | Enc | Sure | Note |
|---|---|---|---|---|---|---|
| chunk upload | photo, file, video, thumbnail | POST `/api/{message,group}/{photo_original,asyncfile,video/file,video/thumb}/upload` | `totalChunk,fileName,clientId,totalSize,imei,chunkId,toid/grid` | S (query) | bundle | |
| `SendPhoto` | after the photo upload | POST `/api/{message,group}/photo_original/send` | `photoId,clientId,desc,width,height[,album keys],toid/grid,rawUrl,thumbUrl,normalUrl/oriUrl,hdUrl[,sizes],language,zsource,jcp,ttl,imei` | S | bundle | which URL keys the server needs is open |
| `SendFile` | after the file upload and `file_done` | POST `/api/{message,group}/asyncfile/msg` | `fileId,checksum,checksumSha,extension,totalSize,fileName,clientId,fType,fileCount,fdata,toid/grid,fileUrl,zsource,jcp,ttl[,imei]` | S | bundle | |
| `SendVideo` | after both video uploads | POST `/api/{message,group}/forward` | `toId,imei` or `grid,visibility`; then `ttl,msgType 5,clientId,msgInfo` | S | bundle | |
| `SendContactCard` | "Send contact" | POST `/api/{message,group}/forward` | as `SendVideo`, `msgType` 6 | S | bundle | |
| `SendVoice` | after the recording's file upload and `file_done` | POST `/api/{message,group}/forward` | `toId,imei` or `grid,visibility`; then `ttl,zsource,msgType 3,clientId,msgInfo` | S | bundle | replaces PC's unused `voicemp3` (HTTP 404); whether MP3 is taken as voice is open |
| `GetQr` | contact card | POST `/api/friend/mget-qr` (Friend) | `fids` | S | bundle | |
| `SendBankCard` | "Send bank account" | POST `/api/transfer/card` (ZinstantMsg) | `binBank,numAccBank,nameAccBank,cliMsgId,tsMsg,destUid,destType` | S | bundle | |
| bank list | the bank card dialog | GET `/api/transfer/conf` | none | S | bundle | |
| media download | pictures, files, stickers, avatars | GET the URL in the message or profile | none | none | bundle | redirects away from Zalo's hosts wait for a press; a 404 shows "expired" |

E2EE media uploads the ciphertext to the same upload paths (`isE2EE`, `eeType`) and sends through
`/api/e2ee/pc/{message,group}/{photo,file,sticker,quote,link,gif,forward,mention,sms}`.

## Seen, delivered, typing, last active

Delivery receipts: at most 50 messages to a request, 150 ms apart. Typing: at most one per chat in 10 s.

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `UserDelivered` | a 1-1 message arrives | POST Chat `/api/message/deliveredv2` | `msgInfos` | S | bundle | logged only; nothing shown |
| `GroupDelivered` | a group message arrives, and reading a group (`seen` 1) | POST Group `/api/group/deliveredv2` | `msgInfos,imei` | S | captured | logged only; nothing shown |
| `SeenV2` | reading a 1-1 chat | POST Chat `/api/message/seenv2` ?nretry | `msgInfos,imei` | S | bundle | logged only; nothing shown |
| `SubtabSeen` | after reading a group | POST Chat `/api/subtab/seen` ?nretry | `msgInfos,imei` | S | captured | logged only; nothing shown |
| `UserTyping` | typing in a 1-1 chat | POST Chat `/api/message/typing` | `toid,destType,imei` | S | bundle | logged only; nothing shown |
| `GroupTyping` | typing in a group | POST Group `/api/group/typing` | `grid,imei` | S | captured | logged only; nothing shown |
| `GetLastOnline` | a 1-1 chat open, at most once a minute | GET Profile `/api/social/profile/lastOnline` | `uid,conv_type,imei` | S | bundle | logged only; nothing shown |

## Reactions, recall, delete, forward, pins

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `React` | react, 1-1 | POST Reaction `/api/message/reaction` | `react_list[{message: json{rMsg[{gMsgID,cMsgID,msgType}],rIcon,rType,source}, clientId}],toid` | S | bundle | the change shown is put back, or an error notice says why |
| `GroupReact` | react, group | POST Reaction `/api/group/reaction` | `react_list[..],grid,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `Undo` | "Recall" (1-1) | POST Chat `/api/message/undo` | `msgId,toid,clientId,cliMsgIdUndo` | S | bundle | the change shown is put back, or an error notice says why; error 211: too late to recall |
| `GroupUndo` | "Recall" (group) | POST Group `/api/group/undomsg` | `msgId,grid,clientId,visibility,cliMsgIdUndo,imei` | S | bundle | the change shown is put back, or an error notice says why; error 211 |
| `MultiUndoUser` | recall a selection (1-1) | POST Chat `/api/message/multi_undo` | `toid,msgs` | S | bundle | the change shown is put back, or an error notice says why |
| `MultiUndoGroup` | recall a selection (group) | POST Group `/api/group/multi_undomsg` | `grid,msgs` | S | bundle | the change shown is put back, or an error notice says why |
| `DeleteUserMessage` | "Delete" (1-1) | POST Chat `/api/message/delete` | `toid,cliMsgId,msgs,onlyMe,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `DeleteGroupMessage` | "Delete" (group) | POST Group `/api/group/deletemsg` | `grid,cliMsgId,msgs,onlyMe` | S | bundle | the change shown is put back, or an error notice says why |
| `ForwardUsers` | forward to people | POST File `/api/message/mforward` | `toIds[{clientId,toUid,ttl}],imei,ttl,msgType,totalIds,msgInfo` | S | bundle | error notice; not queued, not retried |
| `ForwardGroups` | forward to groups | POST File `/api/group/mforward` | `grids[{clientId,grid,ttl}],ttl,msgType,totalIds,msgInfo` | S | bundle | error notice; not queued, not retried |
| `GetGroupPins` | a group opened | GET GroupBoard `/api/board/pin/list` | `groupId,boardVersion,imei` | S | captured | logged; the screen keeps what it had |
| `PinGroupMessage` | pin a group message | POST GroupBoard `/api/board/topic/createv2` | `grid,type,color,emoji,startTime,duration,params,repeat,imei,pinAct` | S | bundle | the change shown is put back, or an error notice says why |
| `PinTopic` | pin a poll, note or reminder | GET GroupBoard `/api/board/pinv2` | `grid,topicId,type` | S | bundle | the change shown is put back, or an error notice says why |
| `UnpinGroupTopic` | unpin in a group | GET GroupBoard `/api/board/unpinv2` | `grid,imei,boardVersion` | S | bundle | the change shown is put back, or an error notice says why |
| `ReorderGroupPins` | reorder pins | POST GroupBoard `/api/board/pin/update` | `groupId,boardVersion` | S | bundle | the change shown is put back, or an error notice says why |
| `GetFriendPins` | a 1-1 chat opened | GET FriendBoard `/api/friendboard/list` | `conversationId,version` | S | captured | logged; the screen keeps what it had |
| `PinFriendMessage` | pin a 1-1 message | GET FriendBoard `/api/friendboard/create` | `conversationId,version,lang` | S | bundle | the change shown is put back, or an error notice says why |
| `UnpinFriendTopics` | unpin in a 1-1 chat | GET FriendBoard `/api/friendboard/multi_unpin` | `conversationId,version,lang` | S | bundle | the change shown is put back, or an error notice says why |
| `UnpinTopic` | not used | GET GroupBoard `/api/board/unpinv2` | `grid,imei,boardVersion` | S | bundle | the dialog or panel says why; nothing changes |
| `ListPinTopics` | not used | GET GroupBoard `/api/board/pin/list` | `groupId,boardVersion,imei` | S | captured | the dialog or panel says why; nothing changes |

## Groups

Group info and member profiles are asked for 100 to a request.

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `GetGroupList` | chat list load; the version check (at most daily) | GET Group `/api/group/getlg/v4` | `- (empty object)` | S | captured | logged; the screen keeps what it had |
| `GetGroupInfo` | new or changed groups | POST Group `/api/group/getmg-v2` | `gridVerMap` | S | captured | logged; the screen keeps what it had; asked again at the next load |
| `GetGroupMembers` | a group opened, unknown members | POST Profile `/api/social/group/members` | `friend_pversion_map` | S | captured | logged; the screen keeps what it had |
| `GetGroupRecent` | a group's history | GET GroupCloud `/api/cm/getrecentv2` ?nretry | `groupId,globalMsgId,count,msgIds,imei,src` | S | captured | load fails: the panel says so, with a retry |
| `CreateGroup` | "New group" | GET Group `/api/group/create/v2` | `clientId,gname,gdesc,members,memberTypes,nameChanged,createLink,clientLang,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `InviteMembers` | add members | POST Group `/api/group/invite/v2` | `grid,members,memberTypes,imei,clientLang` | S | bundle | the dialog or panel says why; nothing changes |
| `InviteMulti` | add a person to several groups | GET Group `/api/group/invite/multi` | `grids,member,memberType,srcInteraction,clientLang` | S | bundle | the dialog or panel says why; nothing changes |
| `KickMembers` | remove a member | POST Group `/api/group/kickout` | `grid,members,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `AddDeputies` | make deputy | GET Group `/api/group/admins/add` | `grid,members,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `RemoveDeputies` | dismiss deputy | GET Group `/api/group/admins/remove` | `grid,members,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `ChangeGroupOwner` | transfer the group | GET Group `/api/group/change-owner` | `grid,newAdminId,imei,language` | S | bundle | the dialog or panel says why; nothing changes |
| `BlockMembers` | block from the group | GET Group `/api/group/blockedmems/add` | `grid,members` | S | bundle | the dialog or panel says why; nothing changes |
| `UnblockMembers` | unblock | GET Group `/api/group/blockedmems/remove` | `grid,members` | S | bundle | the dialog or panel says why; nothing changes |
| `ListBlockedMembers` | blocked list opened | GET Group `/api/group/blockedmems/list` | `grid,page,count,imei` | S | bundle | load fails: the panel says so, with a retry |
| `UpdateGroupSettings` | a group setting switched | GET Group `/api/group/setting/update` | `blockName,signAdminMsg,setTopicOnly,enableMsgHistory,joinAppr,lockCreatePost,lockCreatePoll,lockSendMsg,lockViewMember,bannFeature,dirtyMedia,banDuration,blocked_members,grid,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateGroupInfo` | rename or describe | POST Group `/api/group/updateinfo` | `grid,gname,gdesc,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `LeaveGroup` | leave | POST Group `/api/group/leave` | `grids,imei,silent,language` | S | bundle | the dialog or panel says why; nothing changes |
| `DisperseGroup` | disband | POST Group `/api/group/disperse` | `imei,grid` | S | bundle | the dialog or panel says why; nothing changes |
| `AnalyzeGroup` | storage view of a group | GET Group `/api/group/analyse` | `grid` | S | bundle | logged; the screen keeps what it had |
| `GetGroupLink` | group info with a link | GET Group `/api/group/link/detail` | `grid,imei` | S | bundle | logged; the screen keeps what it had |
| `NewGroupLink` | new join link | GET Group `/api/group/link/new` | `grid,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `DisableGroupLink` | turn the link off | GET Group `/api/group/link/disable` | `grid` | S | bundle | the dialog or panel says why; nothing changes |
| `GetLinkGroupInfo` | a join link pressed | GET Group `/api/group/link/ginfo` | `link,avatar_size,member_avatar_size,mpage` | S | bundle | the dialog or panel says why; nothing changes |
| `JoinGroupLink` | "Join" | GET Group `/api/group/link/join` | `link,clientLang` | S | bundle | the dialog or panel says why; nothing changes |
| `ListPendingMembers` | join requests opened | GET Group `/api/group/pending-mems/list` | `grid,imei` | S | bundle | load fails: the panel says so, with a retry |
| `ReviewPendingMembers` | approve or reject | GET Group `/api/group/pending-mems/review` | `grid,members,isApprove` | S | bundle | the dialog or panel says why; nothing changes |
| `ListGroupInvites` | invitations opened | GET Group `/api/group/inv-box/list` | `mpage,page,invPerPage,mcount,lastGroupId,avatar_size,member_avatar_size` | S | bundle | load fails: the panel says so, with a retry |
| `JoinFromInvites` | accept | GET Group `/api/group/inv-box/join` | `grid,lang` | S | bundle | the dialog or panel says why; nothing changes |
| `DeleteGroupInvites` | decline | GET Group `/api/group/inv-box/mdel-inv` | `invitations,block` | S | bundle | the dialog or panel says why; nothing changes |
| `CreatePoll` | new poll | POST GroupPoll `/api/poll/create` | `group_id,question,options,expired_time,pinAct,allow_multi_choices,allow_add_new_option,is_hide_vote_preview,is_anonymous,poll_type,src,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `GetPollDetail` | a poll shown | POST GroupPoll `/api/poll/detail` | `poll_id,imei` | S | bundle | logged; the screen keeps what it had |
| `VotePoll` | vote | GET GroupPoll `/api/poll/vote` | `poll_id,option_ids,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `AddPollOptions` | add an option | GET GroupPoll `/api/poll/option/add` | `poll_id,new_options,voted_option_ids` | S | bundle | the dialog or panel says why; nothing changes |
| `LockPoll` | close | POST GroupPoll `/api/poll/end` | `poll_id,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `SharePoll` | share | POST GroupPoll `/api/poll/share` | `poll_id,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `CreateTopic` | new note or reminder | POST GroupBoard `/api/board/topic/createv2` | `grid,type,color,emoji,startTime,duration,params,repeat,src,imei,pinAct` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateTopic` | edit it | POST GroupBoard `/api/board/topic/updatev2` | `grid,type,color,emoji,startTime,duration,params,topicId,repeat,imei,pinAct` | S | bundle | the dialog or panel says why; nothing changes |
| `RemoveTopic` | delete it | POST GroupBoard `/api/board/topic/remove` | `grid,topicId,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `ListBoard` | board opened | GET GroupBoard `/api/board/list` | `group_id,board_type,page,count,last_id,last_type,imei` | S | bundle | load fails: the panel says so, with a retry |
| `ListGroupReminders` | reminders opened | GET GroupBoard `/api/board/listReminder` | `objectData,imei` | S | captured | load fails: the panel says so, with a retry |
| `ListUserReminders` | 1-1 reminders | GET GroupBoard `/api/board/oneone/list` | `objectData` | S | bundle | load fails: the panel says so, with a retry |
| `CreateUserReminder` | 1-1 reminder | POST GroupBoard `/api/board/oneone/create` | `src,objectData,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateUserReminder` | edit | POST GroupBoard `/api/board/oneone/update` | `reminderId,objectData` | S | bundle | the dialog or panel says why; nothing changes |
| `RemoveUserReminder` | delete | POST GroupBoard `/api/board/oneone/remove` | `uid,reminderId` | S | bundle | the dialog or panel says why; nothing changes |
| `RespondReminder` | answer an event | POST GroupBoard `/api/board/topic/updateEventResponse` | `grid,type,eventId,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `ListReminderResponses` | who answered | GET GroupBoard `/api/board/topic/listResponseEvent` | `eventId` | S | bundle | logged; the screen keeps what it had |
| `GetReminder` | not used | GET GroupBoard `/api/board/topic/getReminder` | `eventId,imei` | S | bundle | logged; the screen keeps what it had |

## Contacts

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `GetMe` | sign-in; the session check after three refused connections | GET Profile `/api/social/profile/me-v2` | `avatar_size,imei` | S | captured | logged; the screen keeps what it had |
| `GetFriends` | friend list older than 36 h | GET Profile `/api/social/friend/getfriends` ?nretry | `incInvalid,page,count,avatar_size,actiontime,imei` | S | captured | logged; the screen keeps what it had |
| `VerifyFriends` | a friend list not checked for a day | POST Profile `/api/social/friend/verify` | `phonebook_version,friend_pversion_map,avatar_size,language,imei` | S | bundle | logged; the screen keeps what it had |
| `GetProfilesV2` | profiles of an account that changed | POST Profile `/api/social/friend/getprofiles/v2` | `phonebook_version,friend_pversion_map,avatar_size,language,show_online_status,imei` | S | captured | logged; the screen keeps what it had |
| `GetMiniProfiles` | names of unknown senders; expiring avatars | POST Profile `/api/social/friend/getminiprofiles` | `friend_ids,avatar_size,incInvalid,srcReq` | S | captured | logged; the screen keeps what it had |
| `ListAliases` | chat list load | GET Alias `/api/alias/list/v2` ?nretry | `page,count,src,imei` | S | captured | logged; the screen keeps what it had |
| `FindUser` | search by phone number | GET Friend `/api/friend/profile/get` | `phone,avatar_size,language,imei,reqSrc` | S | bundle | the dialog or panel says why; nothing changes |
| `FindByUsername` | search by username | GET Friend `/api/friend/search/by-user-name` | `user_name,avatar_size` | S | bundle | the dialog or panel says why; nothing changes |
| `SendFriendRequest` | add friend | POST Friend `/api/friend/sendreq` | `toid,msg,reqsrc,imei,language` | S | bundle | the dialog or panel says why; nothing changes |
| `AcceptFriend` | accept | POST Friend `/api/friend/accept` | `fid,language` | S | bundle | the dialog or panel says why; nothing changes |
| `RejectFriend` | reject | POST Friend `/api/friend/reject` | `fid` | S | bundle | the dialog or panel says why; nothing changes |
| `UndoFriendRequest` | withdraw | POST Friend `/api/friend/undo` | `fid` | S | bundle | the dialog or panel says why; nothing changes |
| `GetRequestStatus` | a profile opened | GET Friend `/api/friend/reqstatus` | `fid,imei` | S | bundle | logged; the screen keeps what it had |
| `RemoveFriend` | unfriend | POST Friend `/api/friend/remove` | `fid,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `BlockUser` | block | POST Friend `/api/friend/block` | `fid,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `UnblockUser` | unblock | POST Friend `/api/friend/unblock` | `fid,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `BlockFeed` | hide their posts | POST Friend `/api/friend/feed/block` | `fid,isBlockFeed,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `ListBlocked` | block list opened | GET Friend `/api/friend/blocklistv2` ?nretry | `page,count,avatar` | S | captured | load fails: the panel says so, with a retry |
| `BlockOa` | block an Official Account | POST Profile `/api/social/oa/block` | `oaid` | S | bundle | the dialog or panel says why; nothing changes |
| `UnblockOa` | unblock it | POST Profile `/api/social/oa/unblock` | `oaid` | S | bundle | the dialog or panel says why; nothing changes |
| `ListSentRequests` | contacts tab | GET Friend `/api/friend/requested/list` | `imei` | S | bundle | load fails: the panel says so, with a retry |
| `ListRecommendations` | contacts tab | GET Friend `/api/friend/recommendsv2/list` | `imei` | S | bundle | load fails: the panel says so, with a retry |
| `DismissRecommendation` | dismiss a suggestion | POST Friend `/api/friend/recommendsv2/remove` | `uid,src,type` | S | bundle | the dialog or panel says why; nothing changes |
| `ReadRequests` | requests seen | POST Friend `/api/friend/recommendsv2/read-requests` | `uids_seen` | S | bundle | logged only; nothing shown |
| `ReadContactTab` | contacts tab opened | POST Friend `/api/friend/read-contact-tab` | `ts` | S | bundle | logged only; nothing shown |
| `LastReadContactTab` | not used | GET Friend `/api/friend/last-read-contact-tab` | `- (empty object)` | S | bundle | logged only; nothing shown |
| `ListOnlineFriends` | contacts tab | GET Profile `/api/social/friend/onlines` | `imei` | S | bundle | logged; the screen keeps what it had |
| `RelatedGroups` | a profile: common groups | POST Friend `/api/friend/group/related` | `friend_ids,imei` | S | bundle | logged; the screen keeps what it had |
| `GetQrCodes` | a QR code or contact card | POST Friend `/api/friend/mget-qr` | `fids` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateNickname` | set a nickname | GET Alias `/api/alias/update` | `friendId,alias,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `RemoveNickname` | clear it | GET Alias `/api/alias/remove` | `friendId` | S | bundle | the change shown is put back, or an error notice says why |
| `ReportAbuse` | report | POST Profile `/api/social/profile/reportabuse` | `uidTo,type,reason,content,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `GetFullAvatar` | avatar opened | GET Profile `/api/social/profile/avatar` | `fid,imei` | S | bundle | logged; the screen keeps what it had |

## Chat list

Every list is read once per load. The hidden chats are read again after 3 s, doubling to 5 min, while that fails (nothing is shown until they are known).

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `GetLastMsgs` | sign-in and reconnect | GET Conversation `/api/preloadconvers/get-last-msgs` | `threadIdLocalMsgId,imei` | S | captured | load fails: the panel says so, with a retry |
| `ListPinned` | chat list load | GET Conversation `/api/pinconvers/list` | `imei` | S | captured | logged; the screen keeps what it had |
| `ListHidden` | chat list load | GET Conversation `/api/hiddenconvers/get-all` | `imei` | S | captured | no chat shown; retried as above |
| `ListArchived` | chat list load | GET Label `/api/archivedchat/list` | `version,imei` | S | captured | logged; the screen keeps what it had |
| `GetUnreadMarks` | chat list load | GET Conversation `/api/conv/getUnreadMark` | `- (empty object)` | S | captured | logged; the screen keeps what it had |
| `GetLabels` | chat list load | GET Label `/api/convlabel/get` | `imei` | S | captured | logged; the screen keeps what it had |
| `GetMute` | chat list load | GET Profile `/api/social/profile/getmute` | `imei` | S | captured | logged; the screen keeps what it had |
| `UpdatePinned` | pin a chat | POST Conversation `/api/pinconvers/updatev2` | `actionType,conversations` | S | bundle | the change shown is put back, or an error notice says why |
| `AddUnreadMark` | mark unread | POST Conversation `/api/conv/addUnreadMark` | `param` | S | bundle | the change shown is put back, or an error notice says why |
| `RemoveUnreadMark` | mark read | POST Conversation `/api/conv/removeUnreadMark` | `param` | S | bundle | the change shown is put back, or an error notice says why |
| `UpdateArchived` | move to "Other" | POST Label `/api/archivedchat/update` | `ids,version,actionType,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `UpdateHidden` | hide or unhide | POST Conversation `/api/hiddenconvers/add-remove` | `del_threads,add_threads,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `UpdateHiddenPin` | set the PIN | GET Conversation `/api/hiddenconvers/update-pin` | `new_pin,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `SetMute` | mute | POST Profile `/api/social/profile/setmute` | `toid,duration,action,startTime,muteType,imei` | S | bundle | the change shown is put back, or an error notice says why (also saved here) |
| `UpdateLabels` | edit labels | POST Label `/api/convlabel/update` | `labelData,version,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `DeleteUserConversation` | delete a chat (1-1) | POST Chat `/api/message/deleteconver` | `toid,cliMsgId,conver,onlyMe,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `DeleteGroupConversation` | delete a chat (group) | POST Group `/api/group/deleteconver` | `grid,cliMsgId,conver,onlyMe,imei` | S | bundle | the change shown is put back, or an error notice says why |
| `GetBlockSharingConvers` | sign-in | GET Conversation `/api/conv/blocksharing/getConvers` | `- (empty object)` | S | captured | logged only; nothing shown |
| `GetAutoDeleteConvers` | first send, and after a reconnect | GET Conversation `/api/conv/autodelete/getConvers` | `- (empty object)` | S | captured | sends wait 5 s at most, then go with what is known and say "could not be checked"; read again after 2 s, doubling to 5 min |
| `UpdateAutoDeleteConvers` | set a disappearing time | POST Conversation `/api/conv/autodelete/updateConvers` | `threadId,isGroup,ttl,clientLang` | S | bundle | the dialog or panel says why; nothing changes |

## Stickers, GIFs, quick messages

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `SendSticker` | a sticker, 1-1 | POST Chat `/api/message/sticker` ?nretry | `stickerId,cateId,type,clientId,imei,zsource[,suggestKeyword],ttl,toid` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupSticker` | a sticker, group | POST Group `/api/group/sticker` ?nretry | `stickerId,cateId,type,clientId,imei,zsource[,suggestKeyword],ttl,grid` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGif` | a GIF, 1-1 | POST File `/api/message/gif` ?nretry | `thumb,width,height,msg,type,href,contentId,visibility,src,ttl,grid,toid,clientId` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `SendGroupGif` | a GIF, group | POST File `/api/group/gif` ?nretry | `as SendGif, with visibility and grid` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `GetStickerCatalogue` | sticker store | GET Sticker `/api/message/sticker/category/list/v2` | `- (empty object)` | S | captured | load fails: the panel says so, with a retry |
| `GetMyStickerPacks` | sticker picker | GET Sticker `/api/message/sticker/personalized/list` | `imei` | S | captured | load fails: the panel says so, with a retry |
| `GetStickerPackInfo` | a pack opened | GET Sticker `/api/message/sticker/category/detail` | `cid` | S | captured | load fails: the panel says so, with a retry |
| `GetPackStickers` | a pack shown | GET Sticker `/api/message/sticker/category/sticker_detail` | `cid` | S | captured | load fails: the panel says so, with a retry |
| `GetStickerDetail` | an unknown sticker | GET Sticker `/api/message/sticker/sticker_detail` | `sid` | S | captured | logged; the screen keeps what it had |
| `UpdateMyStickerPacks` | add, remove, order packs | GET Sticker `/api/message/sticker/personalized/update` | `version,sticker_cates,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `SearchStickers` | sticker search, after a pause in typing | GET Sticker `/api/message/sticker/search` | `keyword,limit,srcType,imei` | S | captured | logged; the screen keeps what it had |
| `GetStickerSuggestKeywords` | first typing with suggestions on | GET Sticker `/api/message/sticker/suggest/keywords` | `imei` | S | captured | logged only; nothing shown |
| `SuggestStickers` | a keyword typed, once each | GET Sticker `/api/message/sticker/suggest/stickers` | `keyword,gif,guggy,imei` | S | captured | logged only; nothing shown |
| `GifTrending` | GIF tab | GET Sticker `/api/message/giphy/trending` | `offset,limit,imei` | S | captured | load fails: the panel says so, with a retry |
| `GifSearch` | GIF search | GET Sticker `/api/message/giphy/search` | `keyword,offset,limit` | S | bundle | load fails: the panel says so, with a retry |
| `GetQuickMessages` | first "/" | GET QuickMessage `/api/quickmessage/list` | `version,lang,imei` | S | captured | the stored copy is used |
| `CreateQuickMessage` | new quick message | GET QuickMessage `/api/quickmessage/create` | `keyword,message,type,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateQuickMessage` | edit | GET QuickMessage `/api/quickmessage/update` | `itemId,keyword,message,media,type` | S | bundle | the dialog or panel says why; nothing changes |
| `DeleteQuickMessages` | delete | GET QuickMessage `/api/quickmessage/delete` | `itemIds` | S | bundle | the dialog or panel says why; nothing changes |

## Encryption (API)

E2EE chats send through the `/api/e2ee/pc/` forms with the signal ciphertext; the websocket commands 540-564 are in the last section. An E2EE chat never falls back to the plain path.

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `SendE2eeText` | text in an encrypted chat (the path is built in `e2ee.rs`) | POST ChatE2ee `/api/e2ee/pc/message/sms` ?nretry | `listParams,destType,threadId,clientId` | S | bundle | queued (outbox). Not reached: retried after 5, 15, 60, 300 s; refused: row "Failed" with Zalo's reason; answer lost: "unconfirmed", sent again only by the user |
| `E2eeDelivered` | an encrypted 1-1 message arrives | POST ChatE2ee `/api/e2ee/pc/t/message/delivered` | `msgInfos` | S | bundle | logged only; nothing shown |
| `GetE2eeGroups` | encryption set up, after connecting | GET Group `/api/group/getlg/e2ee` | `- (empty object)` | S | bundle | logged; the screen keeps what it had |
| `EncryptUserIds` | group keys, contact cards | GET Profile `/api/gid/encrypt` | `noiseUids` | S | bundle | the dialog or panel says why; nothing changes |
| `DecryptGlobalIds` | a group member named by global id | GET Profile `/api/gid/decrypt` | `globalUids` | S | captured | logged; the screen keeps what it had |

## Own profile, settings, account

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `UpdateProfile` | edit profile | POST Profile `/api/social/profile/update` | `name,gender,dob,language` | S | bundle | the dialog or panel says why; nothing changes |
| `SetUserMode` | online or invisible | GET Profile `/api/social/profile/mode` | `mode` | S | bundle | the dialog or panel says why; nothing changes |
| `SetStatus` | set a status | POST Profile `/api/social/profile/status` | `status` | S | bundle | the dialog or panel says why; nothing changes |
| `ListAvatarHistory` | earlier pictures | GET Profile `/api/social/avatar-list` | `page,albumId,count,photoId` | S | bundle | load fails: the panel says so, with a retry |
| `ReuseAvatar` | use one again | GET Profile `/api/social/reuse-avatar` | `photoId,isPostSocial` | S | bundle | the dialog or panel says why; nothing changes |
| `GetPrivacySettings` | privacy settings opened | GET Auth `/api/setting/me` | `-` | S | bundle | load fails: the panel says so, with a retry |
| `SetPrivacySetting` | a privacy setting switched | GET Auth `/api/setting/update` | `<the one setting>: number` | S | bundle | the change shown is put back, or an error notice says why |
| `SetTwoFactor` | two-step verification | GET Auth `/api/update/setting/2FA` | `updateType,submitOTP,otp,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `ListAutoReplies` | auto-reply page | GET AutoReply `/api/autoreply/list` | `version,cliLang` | S | bundle | load fails: the panel says so, with a retry |
| `CreateAutoReply` | new auto-reply | POST AutoReply `/api/autoreply/create` | `cliLang,enable,content,startTime,endTime,recurrence,scope,uids` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateAutoReply` | edit | POST AutoReply `/api/autoreply/update` | `cliLang,id,enable,content,startTime,endTime,recurrence,scope,uids` | S | bundle | the dialog or panel says why; nothing changes |
| `DeleteAutoReply` | delete | POST AutoReply `/api/autoreply/delete` | `cliLang,id` | S | bundle | the dialog or panel says why; nothing changes |
| `ListCatalogs` | product catalog page | POST Catalog `/api/prodcatalog/catalog/list` | `version_list_catalog,limit,last_product_id,page` | S | bundle | load fails: the panel says so, with a retry |
| `ListProducts` | a catalog opened | POST Catalog `/api/prodcatalog/product/list` | `catalog_id,limit,version_catalog,page,last_product_id` | S | bundle | load fails: the panel says so, with a retry |
| `CheckMaintenance` | after sign-in, then hourly | GET Maintenance `/api/chk` | `- (empty object)` | S | bundle | logged only; nothing shown |

## To-do, translation, voice to text

| Request | Trigger | Method, domain, path | Parameters, in order | Enc | Sure | When it fails |
|---|---|---|---|---|---|---|
| `VerifyTodos` | sign-in, when the account has the feature | GET Board `/api/board/personal/todo/verify` | `scrollId,lastUpdatedTime,imei` | S | bundle | logged; the screen keeps what it had |
| `CreateTodo` | new task | POST Board `/api/board/personal/todo/create` | `assignees,dueDate,content,description,extra,dateDefaultType,status,watchers,schedule,src,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `UpdateTodo` | edit | POST Board `/api/board/personal/todo/update` | `toUid,isGroup,id,assignees,content,creator,dateDefaultType,description,dueDate,extra,watchers,status,schedule` | S | bundle | the dialog or panel says why; nothing changes |
| `SetTodoStatus` | tick | GET Board `/api/board/personal/todo/status` | `id,status,imei` | S | bundle | the dialog or panel says why; nothing changes |
| `DeleteTodo` | delete | GET Board `/api/board/personal/delete` | `id` | S | bundle | the dialog or panel says why; nothing changes |
| `GetTodo` | a task message opened | GET Board `/api/board/personal/get` | `id,imei` | S | bundle | logged; the screen keeps what it had |
| `DingTodo` | remind the assignees | GET Board `/api/board/personal/todo/ding` | `taskIds` | S | bundle | the dialog or panel says why; nothing changes |
| `TranslateMessage` | "Translate" | POST AiFeatures `/api/aifeatures/translate/v1/manual` | `reqId,threadId,type,srcLang,desLang,msg` | S | bundle | the dialog or panel says why; nothing changes |
| `VoiceToText` | "Voice to text" | POST AiFeatures `/api/aifeatures/voice2text` | `url` | S | bundle | "failed", with retry where it can help |

## Calls

Signalling is POST or GET on the VoiceCall domain, session-encrypted; parameters and order are in
`calls.md` (1-1: sections 3 and 4, group: the group sections), from the bundle only, never tried
live. A call that cannot be set up ends with a reason in the call window and a "call again"
button; nothing is retried by itself, and no ringing request is repeated.

| What | Paths |
|---|---|
| 1-1 call | `/api/voicecall/{conf,requestcall,request,ringring,answer,answerack,cancel,endcall,holdreq,holdresp,unholdreq,unholdresp,requestsharescreen,logendcall}` |
| group call | `/api/voicecall/group/{requestcall,request,adduser,answer,cancel,endcall,ringring,state,finish,notify,ping,broadcast,join,sharescreen}` |
| media | UDP/TCP to the relay the server names (`zrtp`, SRTP): not HTTP, only during a call |

## Sign-in and session

| Request | Trigger | Path (Auth domain) | Enc | Sure | When it fails |
|---|---|---|---|---|---|
| server info | sign-in; to-do switch | GET `/api/login/getServerInfo` | P | captured | sign-in shows the reason |
| QR code and long polls | "Sign in with QR" | `/api/login/reqqr`, then the scan and confirm URLs it answers with | P | captured (web), bundle | a new code is offered |
| session | after the QR or password | GET `/api/login/getLoginInfo` | P | captured | sign-in shows the reason |
| password sign-in | the phone number form | `/api/login/getCaptcha`, `/api/login/loginByPasswv2` | P | bundle | the form says why; nothing is retried |
| password reset | "Forgot password" | `/api/register/verifyPhone`, `/api/register/validateActiveCode`, `/api/login/loginByResetPwd` | P | bundle | as above |

zalor sends no `/keepalive`, no session renewal and no logout request: signing out forgets the
session on this computer only.

## Websocket and phone sync

The realtime socket (`zpw_ws`) carries the arriving messages and: authentication, ping (180 s,
or the server's value), queue pulls after connecting, reconnect (2, 3, 5, 8 s, then growing to
60 s with jitter; 60 s after "kicked"; a second client taking over ends it), the E2EE key
commands 540-564 (`e2ee.md`, only for a device set up by the user, and key questions for chats
known as encrypted) and phone sync 590-592 (`sync-v2-flow.md`, only on "Sync messages from the
phone"; its files are fetched by URL). Arriving messages are stored before the queue position
moves on.

## Differences found and fixed

| What | Was | Is (source) |
|---|---|---|
| delivery receipts | all of a burst in one request | 50 a request, 150 ms apart (`sendDelivered`, `ack_seen.queue_delay`) |
| `getmg-v2` | every group in one request | 100 a request (`group_config.num_max_group_a_req`) |
| `getminiprofiles` for names | every unknown person in one request | 100 a request (as `avatar_link_renew.batch_size`) |
| voice `clientId` | a number | text (`sendVoice`) |
| group reply and group mention | no `language` | `language` (`sendQuoteMessage`, `sendMentionMessage`) |

## Still open

Only a live account settles these; `live-checks.md` lists the checks in order.

- PC counts `nretry` up when it repeats a request; zalor always sends 0. zalor repeats a send
  only when nothing reached the server, so 0 is true then.
- PC adds a few keys zalor leaves out (`groupType` on group creation, `srcParams` on a friend
  request, `tab` on pins); PC leaves them out itself when they are unset.
- Answers of every `bundle` request: zalor reads them leniently and treats a non-zero
  `error_code` as the only failure.
