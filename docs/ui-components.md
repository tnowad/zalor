# UI components

Screens are built from `crates/zalor-ui/src/components/`, sized by `style/tokens.rs`, coloured by
`theme::Palette`. `groups/group_admin/confirm.rs` is the worked example.

## Which one

| Need | Use |
|---|---|
| The one main action of a view | `Button::primary(label)` |
| Any other text action | `Button::secondary(label)` |
| Remove, block, delete | `Button::danger(label)` |
| A minor action in a header or line of text | `Button::text(label)` |
| An icon on its own | `IconButton::new(glyph, hint)`, `::painted(hint, paint)` for a drawn icon; `.round()`; `.overlay()` on pictures and video; `.thin(size)` in headers and toolbars |
| A clickable line: icon or avatar, title, subtitle, note, badge, buttons | `ListRow::new(id, title)`, `.show_with(ui, ..)` for trailing buttons, `.avatar_sized` for a shorter row |
| "Are you sure?" and other one-action dialogs | `ConfirmDialog::new(id, title, confirm)`, `.danger()`, `.busy()` |
| The Cancel / OK row of a longer modal | `Footer::new(confirm)` in the footer of `modal::show_form`, which stays in view while the form scrolls |
| A titled group on a settings page | `section::card(ui, title, ..)` |
| The card a page's list fills | `section::page_card` |
| A title inside a card; a title with actions | `section::title`; `section::header` |
| A search box | `TextField::search(id, &mut s)`; `.style(FieldStyle::Filled)` in lists and panels |
| Other one-line input | `TextField::new(id, &mut s)`; `.password()`, `.char_limit(n)`, `.enabled(bool)` |
| A day, or a day and a time | `WhenField::time(id, &mut s)` or `WhenField::past_day(id, &mut s)`; read with `when_field::read` or `read_day` |
| A number, size, date or time as text | `locale_fmt` (a test finds screens that format their own) |
| Text of more than one line | `TextArea::new(id, name, &mut s)`; `.hint()`, `.rows(n)`, `.char_limit(n)`, `.counter()`, `.enabled(bool)`, `.width(w)` |
| Switching between many views on a narrow screen | `tabs::show_scrolling(ui, id, &[(tab, icon, label, waiting)], &mut current)`: one line that scrolls sideways |
| Switching between views of one screen | `tabs::show(ui, id, &tabs, &mut current)` |
| Nothing to list | `EmptyState::new(message)`, `.detail()`, `.icon()` |
| Content on its way | `loading::show` (a button's own work: `Footer::busy`) |
| An unread count | `Badge::new(n)`; `.cap(badge::CAP_CHAT_LIST)` in the chat list only |
| A settings line that is on / off, with an explanation | `Switch::new(id, on).show_row(ui, label, hint)`: both wrap, the whole line is the target |
| A switch beside text you draw yourself | `Switch::new(id, on).label(name).show_at(ui, rect)` |
| Ticking things in a list, or an option that a button then applies | `Checkbox::new(id, on, label)`, `.show(ui)` inline or `.show_row(ui, hint)`; `.hide_label()` for the box alone |
| One of a few choices, all in view | `radio::show(ui, id, &[(value, label)], &mut current)`; `Radio::new(id, selected, label)` for one line |
| One of many choices, or little room | `Dropdown::new(id, name).show(ui, &[(value, label)], &mut current)`; `.width(w)`, `.full_width()` |
| The padded body of a modal with its own buttons | `dialog::body(ui, ..)` |
| A setting bound to a `bool` | `switch::setting(ui, &mut value, label, hint, enabled)` |
| An entry of a popup or context menu | `menu::entry(ui, icon, label)`, `menu::danger` for what takes something away, `menu::submenu` |
| What went wrong, under the thing it is about | `note::error(ui, words)`: say what failed and what to do next |
| A remark inside a form or panel | `note::muted(ui, words)` |
| A settings line with a dropdown or a button | `section::setting(ui, label, hint, control_width, ..)`: the control drops under the words where narrow |
| "Saved", "Failed" after an action | a `Toast` field in the screen's state: `say`, then `show` each frame |

A setting that applies at once is a `Switch`, not a `Checkbox`. `Checkbox` and `Switch` leave the
value to the caller (flip it when clicked); `radio::show` and `Dropdown` set it and return true.
`name` of a `Dropdown` is read aloud, not painted: draw a label beside it where one is needed;
`.placeholder(text)` is shown while nothing is chosen. `TextField::width(w)` narrows a field;
`cancel_label` on `Footer` and `ConfirmDialog` rewords "Cancel".

Item widgets (`ListRow`, `Switch`, `Checkbox`, `Radio`) take an `egui::Id`, so lists can build one from the item's key;
screen-level ones (`ConfirmDialog`, `TextField`, `tabs`, `Toast`) take a static `&str`.

## Keyboard in dialogs

Escape, the close button and the scrim cancel. A one-line field marked `.submits()` lets Enter
press the main button of the `Footer` after it, unless that button is off, busy or `danger()`:
Enter never removes anything. Mark the fields where the typing ends a form, not one that only
adds to a list, and none whose footer sends something other than what was typed. `.autofocus()` puts the keyboard in the field a dialog is opened to fill in.

The main button is at the right and Cancel beside it; where they stack, the main one is on top.
In a menu the entries that take something away come last, after a separator.

## Pictures

`ui_tests/component_gallery.rs` draws every component of `components/gallery.rs`, checks each at every size, and on request
saves a picture of each (they are not kept in git):

```sh
ZALOR_GALLERY_DIR=$PWD/target/gallery cargo test -p zalor-ui component_gallery
```

In a debug build the same list is a page of the app (Settings > About > Components), in either
theme and at a phone's width (`components/gallery.rs`). A new component goes into `ENTRIES` there.

## Menus in the checks

`ui_tests/menu_check.rs` clicks and right-clicks every control of a screen and checks what opens.
`MENUS` lists the files that open a menu and the test for each; a new menu fails until it is there.

## Guards

`cargo test -p zalor-ui guard` fails on egui's own controls, hand-drawn errors and remarks, and
written font sizes, gaps, radii and colours outside `components/`, and on a language key nothing
asks for. `fits_a_finger` (most screens and dialogs run it) draws a screen at 277 (360 with large
text) to 2560 points, light and dark, and fails on words cut off or too faint, controls over one
another, targets under 44 pt and buttons that cannot be reached.

`Button::text` is only as wide as its words. A `Footer` whose labels do not fit on one line stacks
them. `ListRow`'s title and subtitle are cut to one line each: for a two-button row, check it at
320 wide, where the text gets little room.

Every component has an accessible name and shows keyboard focus. A hand-painted control needs
`components::named` (or `named_choice`, or its own `response.widget_info`) and
`components::focus_ring`; words painted by hand go to screen readers with `components::say`. A
`TextField` is named by its hint, or `.name(..)`. See [accessibility.md](accessibility.md).

The `name` of a `TextArea` is read aloud, not painted: draw a heading above it where one is needed.
The composer and message bubbles have no component.

## Values

| What | From |
|------|------|
| Font size | `text`: BADGE 11, CAPTION 12, SMALL 13, BODY 14, SUBTITLE 15, TITLE 16, HEADLINE 18, LARGE 20, DISPLAY 24, HERO 28 |
| Icon size | `size`: ICON_SMALL 14, ICON 18, ICON_LARGE 24, ICON_EMPTY 56 |
| Gap | `space`: XXS 2, XS 4, S 6, M 8, L 12, XL 16, PAGE 20, XXL 24; `pad` is the same for margins |
| Corner radius | `radius`: HAIR 2, SMALL 4, CONTROL 6, CARD 8, LARGE 12, PILL 16 |
| Colour of the theme | `theme::Palette`: `primary` for accent text and icons, `primary_fill` under `on_primary` |
| Colour over pictures and video | `tokens::overlay` |
| Call and status controls | `tokens::status` |

- Round a size to the scale. A token is added only for a value with a meaning of its own.
- Text needs 4.5:1 against its ground in both themes; `style/theme.rs` tests the palette's pairs.
  High contrast (`style/look.rs`, 7:1) comes through `theme::palette(ui)`: a screen that names
  `theme::LIGHT` or `palette_of` directly does not get it.
- Every control needs a name a screen reader can read (`app/a11y_walk_tests.rs`). Nothing moves
  on its own when `look::reduced_motion` says so.
  Login stays light on purpose.
- `ui_guard_tests/values.rs` fails on a font size, gap, radius or colour written in a screen.
  Values that are data (avatar palette, drawing colours, chart series, an illustration) are
  listed there, a count per file with the reason. A `const` holding a number counts where it
  is given as a font size, gap or radius, in a second list in that file: keep those for the
  geometry of one drawing.
- A dialog's main buttons stay in view: put them in the footer of `modal::show_form` (a form
  and its `dialog::Footer`) or `modal::show_pinned`; `ConfirmDialog` does. The size tests
  (`fits_a_finger`) fail on a primary button or a `Footer` that only scrolling reaches, but for
  the files listed there with a reason.

## Touch and size

- Touch is not width. Ask `input_mode::is_touch(ctx)` for input, `LayoutMode` for panes,
  `layout::is_phone_dialog` for sheets, `HeightClass` for short windows.
- The components enlarge their own targets. Hand-painted targets use
  `input_mode::target(ctx, compact)`, which gives at least 44 pt under a finger.
- Do not put a 44 pt control in a fixed 32 or 40 pt strip: take the strip's height from
  `input_mode::target` too.
- egui's own `checkbox`, `radio_value`, `selectable_value`, `ComboBox` and menu items stay small
  under a finger: use `Switch`, `Checkbox`, `radio`, `Dropdown`, `tabs` or a `ListRow`.
- Call `scroll::finger_scroll(ui, &output)` after every `ScrollArea` you show: without it the
  first finger drag of a session does not scroll. `modal::show`, `menu_body` and `Dropdown`
  already do.
- A widget inside a layout you painted yourself goes through `components::place(ui, rect, w)`,
  which leaves the cursor where it is.
- A list that scrolls inside a page or dialog that scrolls goes in `scroll::inner_list`: with
  large text it is laid out whole and only what is around it scrolls.
- Text may be twice its size (Android's largest font). Take row heights from the font
  (`ui.fonts_mut(|f| f.row_height(..))`, `list_row::chat_row_height`), never from a constant
  alone, and let words wrap or be cut with the full text reachable. `fits_a_finger` and the menu
  checks draw at 200% on 320 points.
- A popup or context menu puts its items in `components::menu_body` (finger-sized, scrolls in a
  short window). `components::touch_rows` alone enlarges egui's buttons in an inline row.
- Hover must not be the only way to reach an action.
- Modals go through `modal::show`; below 600 pt wide they are full-screen sheets.

## Migrating a screen

1. Take sizes and colours from `tokens` and the palette (see "Values" below).
2. Replace hand-painted controls with components, then delete the local helper.
   `ui_guard_tests.rs` fails on egui's own buttons, checkboxes, radios, combo boxes, selectable
   labels and text edits outside `components/`; deliberate uses are listed there, a count per file
   with its reason, so one more in a listed file fails too.
3. In a modal body use `modal::max_width(ui, w)`, never `ui.set_max_width(w)`. Do not set widths
   above the room there is (`w.min(ui.available_width())`).
4. Give every component with an `id` one that is unique on screen, built from the item's own key
   for lists.
5. Headless tests find buttons by the painted glyph or label: keep them. Look at every changed
   snapshot before accepting it.
