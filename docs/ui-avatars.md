# Avatars

How the official Zalo PC client draws an avatar, and how `crates/zalor-ui/src/media/avatar/mod.rs` does the
same. Source: the PC bundle (`compact-app-pc.*.css`, the avatar component and the module that
holds the initials and colour functions, minified as `YfZ7`; `fLyd` holds the constants). Read
only; everything here is reimplemented from what the code does, not copied.

## 1. Sizes

The component takes a `size` prop that becomes the class `zavatar-<size>`:

| Class | px | Initials font | Ring | Where the bundle uses it (by the class names seen) |
|---|---|---|---|---|
| `xxs` | 16 | 6 | 1 | seen-by avatars under a message |
| `xs` | 24 | 8 | 1 | message-info thumbs, recent-list rows |
| `s` | 32 | 12 | 1 | share dialog rows, mini chat |
| `m` | 40 | 14 | 1 | chat list entries, member rows, friend lists, message avatars |
| `l` | 48 | 18 | 1 | friend/contact list, group-center rows |
| `xl` | 56 | 22 | 2 | friend-request cards |
| `xxl` | 72 | 28 | 2 | profile card, edit-alias |
| `xxll` | 80 | 28 | 2 | |
| `xxxl` | 96 | | 2 | group preview, create-group |

The older chat list uses its own `avatar--l` family (48 px box). The initials font of an off-table
size is 3/8 of the diameter (`layout::initials_font`).

Where zalor draws avatars (`CONTEXTS` in `media/avatar/tests.rs` renders each):

| Context | px | Size class |
|---|---|---|
| Chat list row | 48 | `l` |
| Conversation header | 48 (40 compact) | `l` / `m` |
| Message log | 40 | `m` |
| Seen by | 16 | `xxs` |
| Reactions dialog | 36 | (between `s` and `m`; row layout) |
| Info panel | 56 | `xl` |
| Contacts | 48 | `l` |
| Mention suggestions | 32 | `s` |
| New group picker | 36 | |
| Call prompt and stage | 72 / up to 120 | `xxl` |
| Account dialog | 72 | `xxl` |
| Nav rail | 40 | `m` |

## 2. Shape

A circle (`border-radius: 50%`) clipped to a square crop of the picture (`object-fit: cover`).
Ring: `1px solid var(--border-subtle)` inside the box up to 48 px, 2 px from 56 px. `--border-subtle`
is `rgba(0,0,0,.1)` on light and `rgba(255,255,255,.15)` on dark.

## 3. Without a picture

The initials rule is used when the profile has no avatar URL, or the URL contains `/default`
(Zalo's stock picture). Otherwise the picture is shown.

### Initials (`A(name)`)

1. Trim; empty gives `#`.
2. Split on whitespace. For a word: NFD-normalise, drop combining marks, map `đ`/`Đ` to `d`/`D`,
   drop everything that is not a letter or digit. If nothing is left the word is *empty*; if the
   first character left is not an ASCII letter or digit (CJK, Cyrillic, Greek, `Æ`, `ß`, `Ł`,
   full-width Latin…) the word is *foreign*.
3. Result = first letter of the **first** word + first letter of the **last** word (only when there
   are two or more words), upper-cased. A foreign first word gives `#` for the whole name; an empty
   word or a foreign last word contributes nothing; an empty result gives `#`.

`Nguyễn Văn Ánh` is `NA`, `Lê Văn Đức` is `LD`, `đức` is `D`, `Lan` is `L`, `😀 Lan` is `L`,
`😀` and `李小龍` are `#`, `Nhóm học tập 2024` is `N2`. Not "last name + first name": the first
and last *words*, accents removed.

Zalor strips accents with a generated table of the letters whose canonical decomposition starts
with an ASCII letter (`media/avatar/latin.rs`), so no normalisation crate is needed.

### Colour (`p(id)`)

`index = Number(id.slice(id.length - 4)) % 9`, over the user id (the group id for groups, the
member id for composite tiles). Quirks reproduced: a three-character id uses only its last
character (`slice(-1)`); ids shorter than three use all of it. The palette (`--V_Gradient_*`,
`linear-gradient(0deg, a, b)`, so `a` at the bottom and `b` at the top):

| Index | Name | Bottom | Top |
|---|---|---|---|
| 0, 7, 8 | `B55B30` | `#0066ff` (dark theme `#0068ff`) | `#529aff` (dark `#8fbfff`) |
| 1 | `SKB55GR55` | `#0fc3ff` | `#4bc377` |
| 2 | `GR60GR40` | `#37b361` | `#88d7a3` |
| 3 | `OR60Y55` | `#eb5e00` | `#ffc70f` |
| 4 | `PU60B40` | `#5a2db4` | `#a385e0` |
| 5 | `PU55B50` | `#6f3fcf` | `#1f78ff` |
| 6 | `PK55PK25` | `#da62ac` | `#fab8e0` |

Text is white (`--text-on-color`), weight 500 (zalor draws semibold, its nearest face).
A non-numeric id would give `NaN` (no background) in the bundle; zalor picks by an FNV hash of it
(only fakes and tests have such ids).

Parity: `media/avatar/tests.rs` holds vectors produced by extracting `A` and `p` from the bundle and
running them with node on synthetic names and ids (initials: 46 names; colour: 35 ids).

### Other fallbacks

- `default-avatar` (a member the client has no data for): grey tile (`--surface-background-subtle`
  `#ebecf0`; dark `--accent-grey-icon` `#38404a`) with the person glyph in `#afb5c1` (dark `#9facbc`).
- `stranger-avatar`: the `B55B30` gradient with a stranger glyph. Zalor does not mark strangers.
- A group with no picture and no member data: the default group image (one of a numbered set).
  Zalor draws the initials disc of the group's id colour.

## 4. Loading and broken pictures

The `<img class="a-child">` has `--surface-background-subtle` as its background (dark
`--accent-grey-icon`) until the picture loads, so a loading avatar is a plain grey disc with the
ring. On `onError` it gets `a-error` (a blank grey disc again), and the id is remembered so it is
not retried (`failedBefore`, `outOfRetry`). Zalor does the same: grey disc while loading
(`media::texture` is `None`), grey disc when the fetch or decode failed, no retry in the session
(`State::request_media`).

## 5. Group avatars without a picture

Used when `isGroup`, no `avatar`, and `topMember` and `totalMember` are known. Slot list (`E()`):

- `totalMember > 4`: the first **3** members and a counter tile showing `totalMember` (`99+` past
  99). The creator comes first; the account itself is skipped unless it is the creator. Missing
  members are padded with default tiles.
- `totalMember <= 4`: the members (first 4), padded with default tiles up to `totalMember`. A lone
  member also gets a counter tile "1".

Layout (`.zavatar-multi.zavatar-N`; sizes at 48 px, scaling with the avatar; `N` is the slot
count, 1 to 4; each tile has the 1 px ring):

| N | Tile | Positions | Stacking |
|---|---|---|---|
| 1 | 48 (full) | top-left | |
| 2 | 32 (2/3) | 1st bottom-left; 2nd top-right | 1st in front |
| 3 | 28 (7/12) | 1st top, centred; 2nd bottom-left; 3rd bottom-right | 1, 2, 3 front to back |
| 4 | 26 (13/24) | TL, TR, BL, BR | z 4, 3, 2, 2 |

Tile sizes measured at 16/24/32/40/48/56/72/96 px agree with the ratios within rounding
(`layout::tiles`). A tile is a person avatar by the rules of §3 (picture, else initials). A
counter tile is `--surface-background-subtle` with `--text-primary` text.

## 6. Badges

| Badge | Box | Place | Look |
|---|---|---|---|
| Online | 12 px | `bottom: 0; right: 0` of the avatar box | `--G60` (`#37b361`, dark `#6acd8b`) with a 1.5 px ring of the surface (`--WA100`), inside the box |
| Admin / owner | 16 px | same | key glyph on `--background-control-alpha`; owner key `--Y40` |
| Verified (OA) | 16 px | same | white disc with the blue verified tick |
| Blocked | 16 px | same | white disc with a red block icon |
| Emoji status | | `right:-2px; top:1px`, translated up | the user's emoji status |

Zalor: `Badge::Online` and `Badge::Verified` (`layout::badge_rect`, scaled down on avatars below
30 px), drawn by `avatar::paint_badge`. Admin, owner, blocked and emoji status are not drawn: the
model has no member roles and no emoji status where avatars are drawn. "My Documents" is a blue
`#0068ff` disc with the cloud glyph. Muted state is not on the avatar (it is a bell mark on the
chat row). The "Zalo" system account has its own artwork in the bundle; zalor draws it as a normal
avatar.

## 7. Picture URLs

Avatar hosts carry the size: `s120-…`, `s160-…`, `s240-…` (`s<N>-<n>-ava-talk.zadn.vn`, signed
query `key`, `time`). All three hosts serve the same signed path (checked live with CDN GETs: the
`s120` answer is often half the bytes of `s160`; other numbers do not resolve). The API calls ask
`avatar_size` 120 or 160, so URLs arrive as either. `avatar::thumb_url` picks the host for the
physical pixels on screen (up to 120 px: `s120`; up to 160: `s160`; else `s240`), so a 16 to 48 px
avatar fetches the small file, and the same user at several sizes shares one fetch.

## 8. Data

- Groups: `getmg-v2` returns `memVerList` (`"<uid>_<version>"`) and `totalMember`; `currentMems`,
  `admins` and `memberIds` are empty on live accounts. The official `topMember`
  (`{id, dName, avatar}`) is filled from `currentMems` when it has entries and otherwise from
  the member lookups below.
- Zalor (`crates/zalor-backend/src/real/groups/group_avatars.rs`): after the chat list loads, for every group
  without a picture it takes the creator first, then the next `memVerList` entries (3 for groups of
  more than four, up to 4 for smaller; the account is skipped in big groups), asks
  `social/group/members` for them in batches of 100 and sends
  `ClientEvent::GroupTopMembers`. The model keeps them in `Conversation::top_members`
  (`#[serde(default)]`, so older chat caches load), which the snapshot saves with the rest of the
  conversation. Pictures load lazily: a tile asks `media::texture` only when its row is drawn.
- Textures are made by `texture::load`, which refuses zero-size images.

## 9. Zalor's implementation

- `avatar::Avatar` (`new`, `user`, `conversation`, `url`, `badge`, `paint`) and the compatibility
  `avatar::show`.
- `avatar::group_slots`, `layout::tiles`, `layout::paint_order`, `layout::badge_rect`,
  `initials`, `palette_index`, `gradient`, `thumb_url`.
- Used by: chat list, header and info panel (`special_chat::avatar`, which also gives the cloud
  tile and verified badge), message log, seen-by, reactions dialog, contacts, mention
  suggestions, new-group picker, call prompt and call stage, account dialog, rail, template cards.
- Not done: admin/owner/blocked badges, emoji status, the stock group images, the stranger glyph,
  `--background-control-alpha` and the "Zalo" system artwork.
