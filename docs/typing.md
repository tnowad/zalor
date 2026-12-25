# Typing with an input method

Vietnamese is typed with Telex or VNI through the system's input method. zalor has none of its
own. This page is what the code does with what each system sends; what is listed as not tried has
steps in [live-checks.md](live-checks.md).

| System | What reaches the text field | Tried on a real one |
|---|---|---|
| Linux, ibus and fcitx on X11 | winit's XIM: the word under way (preedit), then the commit; keys the method keeps never arrive | no |
| Linux, Wayland | winit's `text-input-v3`: preedit, commit and deletions around the cursor; needs a compositor that offers it | no |
| Flatpak | the same two ways, with no extra permission; X11 needs `XMODIFIERS` set as on the host | no |
| Windows, UniKey and EVKey | not input methods: fast Backspace presses and new letters | no |
| Windows, Microsoft's Vietnamese keyboard | preedit and commit, or plain letters | no |
| macOS | preedit and commit | no |
| Android (Gboard, Laban Key) | zalor's bridge (`platform/ime_bridge.rs`): the keyboard edits a real Android text field, and what changed is deleted and inserted around the cursor | no |
| Browser | eframe's hidden input field: what changed, as deletions and text, and composition events | no |

## The order of input

egui and the screens read a whole frame at once: a screen takes Enter or an arrow before its field
has applied the letters typed earlier in the same frame. `platform/typing.rs`, a plugin on the egui
context and so under every field, cuts a frame before such a key (Enter, Tab, Escape, up and down,
a Ctrl or Cmd chord); what follows comes in the next frame. Typing and correcting alone are never
cut.

While a word is under way, Enter only finishes it: it neither sends nor breaks the line, also when
the method passes it on behind the commit. Ctrl+Z does not reach into the word.

The lists for @, / and :emoji are hidden while a word is under way, since their keys are the input
method's then, and come back with the commit.

## Both Unicode forms

"ệ" can be one character (NFC) or three (NFD, as macOS names files). Search, mentions, emoji and
sticker words, the spelling check and sorting treat both alike (`zalor_model::text`: `nfc`,
`fold_vietnamese`, `sort_key`). Names of files sent are put in NFC, as Zalo PC does
(`re/attachments.md`). Message text is sent as typed: nothing in `re/` says Zalo's client changes
it.
