# Data and storage management, auto-download and "save file in folder"

What Zalo PC 26.12.10 does, read from its unpacked bundle, and how zalor maps it. Sources are
`pc-dist/compact-app-pc.<hash>.js` (**CA**) and the language chunks `pc-dist/lazy/lang-en.*.js`,
`lang-vi.*.js`. The code is minified, so each finding gives a search string; byte offsets change
with the build and are given only to locate it (CA of 26.12.10). No network call was made and
nothing was copied from the bundle: the Rust is written from the behaviour below. The only data
taken over is the list of safe extensions (`crates/zalor-model/src/media/file_types.rs`).

Tags: **[B]** read in the bundle; **[Z]** a zalor decision.

## 1. The Files settings

### 1.1 Save file in folder [B]

Search `STR_SETTINGS_FILE_SAVE` (CA@8662397). The Messages/General settings page draws one row: the
folder path (shortened to 25 characters, `getShortenPath(P, 25)`; a click opens it in the file
manager, creating it first when it is gone) and a **Change** button (`STR_CHANGE`) that opens a
folder picker. English "Save file in folder:", Vietnamese "File duoc luu tai thu muc:". There is no
"ask where to save each time" mode.

The default folder comes from the remote config `new_zrf` (search `swap_save_file_path`):
`original_path: "Documents/Zalo Received Files"`, `new_path: "Downloads"`. Files saved there are the
"Zalo Received Files" (ZARF) of the storage page.

zalor [Z]: `FilePrefs::save_dir` (`settings.json` `files.save_dir`); none is the system downloads
folder. **Change** opens the desktop's folder dialog (`rfd`, portal on Linux), **Use default**
clears it. `SystemPlatform::downloads_dir()` reads it for every save; "open" still downloads to
`<data>/media/<uid>/ZaloDownloads/` like the PC's `media/<uid>/ZaloDownloads`. There is no ask-each-time
mode because the PC has none.

### 1.2 Auto-download [B]

Search `STR_FILES_CONF_SEC_AUTO_DOWNLOAD_ENABLE` (CA@8663937): a toggle in the same list as the
typing indicator and YouTube preview toggles, "Auto download Photo/File/Video/Voice messages under
30MB" (vi "Tu dong tai truoc Anh/File/Video/Tin nhan thoai duoi 30MB"). It is the per-account flag
`z_file_enable_auto_download`, **on by default** (`getEnableAutoDownload`, CA@5493297).

The 30 MB: `isExceedSizeLimit` compares the file size to a limit that logs as `">30mb"` /
`"<=30mb"` (CA@3772277), and `predownload_max_file_size: 31457280` (30 x 1024 x 1024) sits in
`downloadConfig` (CA@8537747) beside `predownload_max_video_size: 104857600`. `MAX_AUTO_DOWNLOAD_SIZE`
in the constants module is 10485760, an older figure that the UI text no longer follows. The server
can switch parts off: `auto_download_media: {voice: 0, video: 0}` in the feature defaults.

File types: `new_zrf.blacklist_file_extensions: ["zip"]` (search `blacklist_file_extensions`); the
log calls it `isFileTypeInBlacklist`. That is the only type rule of auto-download.

A second toggle, `STR_FILES_CONF_SEC_THUMB_ENABLE` "Show File thumbnail" (`z_file_enable_thumbnail`,
default on), controls the preview picture on file cards.

zalor [Z]:

| Rule | Where |
|---|---|
| on by default, per installation (`files.auto_download`) | `FilePrefs` |
| at most 30 x 1024 x 1024 bytes; unknown size only for pictures and voice | `FilePrefs::should_auto_download` |
| `.zip` is never fetched ahead | `AUTO_DOWNLOAD_SKIPPED` |
| only files and voice messages that arrive live from someone else (not history, not own sends), two at a time, into `ZaloDownloads` and the download index | `crates/zalor-backend/src/real/files/autodl.rs`, hooked in `Live::message` |
| a later "open" reuses the copy (`files::known_file`); the 7-day shelf life of the index applies | `download_index.rs` |

Differences: pictures are fetched anyway to be shown (the photo cache), so the switch has nothing
to do for them; videos open in the in-app player, which downloads to its own temporary file when
played, so they are not prefetched; the **thumbnail switch is not built**, because zalor's file
cards draw an icon, never a preview picture.

### 1.3 Opening files: the extension whitelist [B]

Search `WHITE_LIST_MODAL` (CA@3289599) and `canOpenFile` (CA@22333183). When a file is opened
(`openItem`, CA@5041706):

1. a name that is not a valid file name, or matches `win_open_item_regex` (`(\$|\@)\(.*\)`), is never
   opened: a "can't open, show in folder" prompt appears;
2. an empty extension, or `white_list_file.enable` being off, or `canOpenFile` true, opens it;
3. otherwise the **WHITE_LIST_MODAL** asks: header `STR_NO_SUPPORT_OPEN_FILE_HEADER`, message
   `STR_WARNING_OPEN_FILE_MESSAGE_NOT_IN_WHITE_LIST` "File $0$ might have unsafe contents, would
   you like to open this file?", a check box `STR_WARNING_OPEN_FILE_NOT_IN_WHITE_LIST_ALWAYS`
   "Always open files that have extension: $0$", and the buttons "Open in folder" / Cancel; the
   file opens through the callback when confirmed.

`canOpenFile` is true when the lower-cased extension (`getExtensionWhitelist`: text after the last
dot) is in the default list (about 450 extensions: documents, pictures, audio, video, archives of
data, source code; no `exe`, `bat`, `sh`, `msi`, `js`, `jar`, `apk`) or in the user's list, the
account flag `z_file_white_list` (a JSON array, `STR_FILES_CONF_WHITE_LIST_USER` "Allowed
extensions"). The remote config `white_list_file: {addition, removal, reset, enable}` edits the
default list. (The similarly named link whitelist is a list of domains and a different feature.)

zalor [Z]: the default list is `file_types::SAFE_EXTENSIONS` (sorted, binary-searched);
`FilePrefs::open_check` returns `Open` or `Confirm { ext }`. The conversation's file click goes
through `storage_ui::OpenGate`, which draws the question (Cancel / Open file, and the "Always open"
box that adds to `files.trusted_extensions`). Settings lists the trusted extensions, each with a
button to ask again. Left out: the invalid-name and `win_open_item_regex` guards (Windows shell
syntax), the "Open in folder" button, and the remote edits of the list. Files opened from places
other than a message's file card (the video viewer's "open externally", file actions) are not gated.

## 2. Resource management (the data page)

### 2.1 Layout [B]

Search `STR_RESMGMT_*`, `[RES-MNT][OVERVIEW]` (CA@8731526), `RES_MNT_CLEAR_CACHE_MODAL`
(CA@1741471). The page "Zalo Data" (`STR_ZALO_USAGE`) shows the total (`zaloUsage`), "Last updated
at $0$ - $1$" and **Refresh**, calculating with a percentage while it measures, and these groups
(the code computes `zaloLocal`, `convData`, `zaRF`, `appData`, `zTemp`, `zaloTemp`, `zaloDBSearch`,
`otherAccounts`, `cacheFolder`, `sticker`, and `systemData = total - convData - zaRF -
otherAccounts - totalCache`):

| Group | Text | Action |
|---|---|---|
| Media message (`STR_CHAT_DATA`, `convData`) | "Photo, video, files, and voice you received on this computer" | **Review and clean up** (`STR_RESMGMT_OPEN_CHAT_DATA`) opens the per-conversation page |
| Zalo Received Files (`zaRF`) | "Files you downloaded to Zalo Received Files folder" | none |
| Cache (`STR_RES_MNT_CACHE_DATA`) | "Temporary data generated to speed up the app, can be cleared to free up some space" | **Clear Cache** |
| System data | "Text message and essential data for app's functionality" | none |
| Other account(s) | "Data of other account(s) previously logged into this device" | **Remove data** |

Each group is switched by a remote flag (`resource_management.enable_calculate_zrf`,
`enable_manage_cache`, `enable_clean_cache`, `enable_clean_other_account_data`). When the disk is
nearly full or full a banner (`STR_RESMGMT_MODAL_ALMOST_FULL`, `..._FULL`, `..._LOW_WARNING_OVERVIEW`)
asks to clean up.

### 2.2 Clear cache [B]

Modal `RES_MNT_CLEAR_CACHE_MODAL` (CA@3690710), 440 wide, close button, footer **Cancel** /
**Clear** (`STR_RESMGMT_CLEAN_CACHE_CONFIRM_BTN`). Body: the size in bold, then "of cache will be
cleared. Your chat history won't be affected" (`STR_RESMGMT_CLEAN_CACHE_DESC`); the page adds "Do
you want to clear cache?" (`..._DESC_2`). Confirming reports the requested size
(`requestDeleteCache`), calls `clearCacheData(cacheFoldersSize, stickersSize)`, then
`handleAfterClearCacheData`. Toasts: "Cleared successfully" / "Clearing failed. Please try again."
What goes: the Chromium `Cache` folders (`cacheFolder`), the sticker folder (counted as cache by
`enable_calculate_sticker_as_cache`), `Zalo Temp` and the system temp folders. Databases, media and
settings stay.

### 2.3 Review and clean up chat data [B]

A page "Resource management" with a back link (`STR_RESMGMT_BACK_TO_MAIN`), a filter
(`STR_RESMGMT_FILTER_ALL_CONVS` "All chats", `..._SINGLE_CHAT_CONVS` "People", `..._GROUP_CONVS`
"Group", `..._OTHER_CONVS` "Official Account"), a name search "Input conversation name"
(`STR_RESMGMT_SEARCH_CONVS`), "Show hidden chats" which asks for the PIN (`STR_RESMGMT_POPUP_HIDDEN`),
a count ("$0$ conversations") and one row per conversation with its size, selectable. **Delete
data** (`STR_RESMGMT_DELETE_RES_TITLE`) opens a confirmation: `STR_DELETE_CHAT_DATA_MULTI_DESC`
"$0$ data including photos, videos, files of $1$ chats will be deleted and unable to recover", with
"Note: Messages will not be deleted" (`STR_RESMGMT_DELETE_RES_NOTE`). Deleting walks the media of
the conversation, unlinks each file (`deletFileWithRename`: rename to `tmp_<name>` then unlink,
`[RES-MNT] Delete file`) and drops the rows; failed removals are kept to retry
(`getAllFailedLocalResourceRemovals`). Error text `STR_DELETE_CHAT_DATA_ERR`; success
`STR_DELETED_CHAT_DATA`.

### 2.4 Remove other accounts' data [B]

`STR_RESMGMT_CLEAN_OTHER_ACCOUNTS_TITLE` "Remove Other account(s)' data": the size, "of chat data
from $0$ previously logged-in account(s) will be removed from this device.", "Caution: once
deleted, this data cannot be recovered"; buttons Cancel / "Remove data". The path template is
`<Database>/{otherUserId}`. Toasts `STR_RESMGMT_CLEAR_OTHER_ACCOUNTS_SUCCESS` / `..._FAIL`.

### 2.5 Move the data folder [B]

`STR_MOVE_DRIVE_*` (about 40 strings): "Move Zalo Data to another drive". It is a Windows drive
picker that copies the whole `ZaloData` folder (calculating, time left, overwrite warning, items
that cannot be moved with Skip / Retry, restart the app, "Your data will remain safe on the
original drive" on failure).

### 2.6 What zalor does [Z]

`crates/zalor-backend/src/storage.rs` (file work, tested on a temporary directory), `crates/zalor-model/src/storage.rs`
(the figures, the filter and ticks), `crates/zalor-ui/src/settings/storage_ui.rs` (the page),
`settings/storage_job.rs` (the page and app protocol, like the backup jobs). A scan and every clean-up run
on the `zalor-storage` thread and finish with a fresh scan.

| Group | zalor | Cleared by |
|---|---|---|
| Media message | `<data>/media/<uid>/ZaloDownloads/` (files opened or fetched ahead). Per conversation: the download index's entries matched to the attachment URLs in the account's chat cache, by kind (photo, video, file, voice) | Review and clean up: the files and index entries of the ticked conversations. Messages, and the chat cache, stay |
| Zalo Received Files | the index's saved entries (files in the user's own save folder); read only | never (the PC does not delete them either) |
| Cache | `<cache>/media` (pictures, avatars), `<cache>/resp_cache`, `<cache>/tmp/<process>` (videos; this running copy's only), `search-index/<uid>.json`, `sticker-store/<uid>.json` | Clear cache: the contents; the folders stay |
| Message history | `messages/<uid>` of the signed-in account (`docs/history.md`), bounded by its limits | by the limits, sign-out |
| System data | the rest of the data folder: `chat-cache`, `list-cache`, `settings-cache`, `drafts`, `todo`, `download-index`, `session.json`, `e2ee`, imported history | never |
| Other accounts | every per-account file or folder of an account that is not signed in (`media/<other>`, the files above named `<other>.json`) | Remove data. Their `session.json` entry, `e2ee/` keys and trust links stay, so signing in to them again works |

Signing out removes the account's files and the picture cache (`docs/settings.md`, "Signing
out").

Account ids are checked to be plain ids before they become a path. A chat that was never opened
in this run has no messages in the cache, so media downloaded for it counts in the total but has no
row; the total and the groups are always right.

Differences from the PC: no tabs by file type, conversations behind the hidden-chat PIN are left out of the list (the PC lists them after the PIN is typed; their media still counts in the totals and cannot be cleaned here), no
disk-full banner, no percentage while measuring (a spinner), no retry list of failed removals
(a failure shows "Clearing failed" and the next scan shows what is left), the move-drive feature is
not built (a Linux user can point `XDG_DATA_HOME` elsewhere; a data folder move inside the running
app would need the whole client to stop and resume), and the avatar and picture cache is bounded on
its own (1 GiB, `real/files/media_cache.rs`) so it is also cleared by Clear cache, unlike the PC where
that is the Chromium cache.
