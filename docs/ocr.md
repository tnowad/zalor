# Text in photos

zalor reads the text in a picture so that it can be selected and copied, and, if the user turns
it on, so that photos can be found by their words. **Recognition happens on the device only.**
The picture goes to the engine in memory (to Tesseract through a pipe), nothing is written to
disk, no network connection is made, and no model is ever downloaded by zalor. The code is
`crates/zalor-ocr` (engines) and `crates/zalor-ui/src/ocr` (screens).

## Which engine, and why

Vietnamese with all its marks matters most. What was checked (December 2026):

| Engine | Licence | Vietnamese | Size | Verdict |
|---|---|---|---|---|
| Tesseract 5, installed by the user or distribution | Apache-2.0 | yes: `vie` model | program and libraries about 10 MB, `vie` 0.5 MB, `eng` 4 MB; nothing added to zalor | **used** (Linux, Windows, macOS) |
| Apple Vision (`VNRecognizeTextRequest`) | part of macOS | on recent systems; zalor asks `supportedRecognitionLanguages` and takes what is there | nothing added | **used** on macOS (**unverified**: never run) |
| `Windows.Media.Ocr` | part of Windows | **no**: Microsoft's table of language features lists 35 OCR languages and `vi-VN` is not one | nothing added | **used** as the last choice, with a note that marks are lost (**unverified**: never run) |
| `ocrs` (pure Rust) | MIT/Apache-2.0, models CC-BY-SA | **no**: its alphabet is ASCII (`DEFAULT_ALPHABET`) | models about 12 MB to download | rejected |
| PaddleOCR models (PP-OCRv5, v6, `latin`, `vi` dictionaries) run through an ONNX runtime | Apache-2.0 | **no**: each dictionary lacks 66 to 108 of the Vietnamese letters with marks | 10 to 20 MB to download | rejected |
| Google ML Kit (Android, bundled model) | Google's terms, not an open licence | yes | about 4 MB | rejected: not permissive, and ties the app to Google |
| Tesseract compiled into zalor | Apache-2.0 | yes | a C++ build for every target, several MB of binary | not done; the route for Android if it is wanted |

The order (`zalor_ocr::detect`): a Tesseract that has `vie`; else Apple Vision or Windows'
engine; else a Tesseract with `eng` only. **With none, the app shows nothing of this.** So:

- **Linux**: needs `tesseract-ocr` and `tesseract-ocr-vie` (names vary by distribution).
- **Windows**: Tesseract (the UB Mannheim installer, with Vietnamese chosen) for full
  Vietnamese; else the system's engine, without most marks.
- **macOS**: works as it is.
- **Android and web**: no feature. Android has no system OCR, and the two ways to add one are
  above.

## Limits

`zalor_ocr::Limits`: pictures over 64 megapixels are refused; larger than 9 megapixels or 6000
pixels a side are scaled down; small ones are doubled. A run is stopped after 45 seconds, or
when the user closes what asked for it (Tesseract's process is killed; the two system engines
finish and the answer is thrown away). At most 20 000 words are kept. All of it runs on a worker
thread, one picture at a time.

## How good it is

Measured with Tesseract 5.3.4 and the `tessdata_fast` `vie`+`eng` models of Ubuntu 24.04, on
pictures that `crates/zalor-ocr/tests/recognise.rs` draws with zalor's font (share of wrong
characters):

| Picture | Wrong |
|---|---|
| Vietnamese, 32 px letters | 0.4 % |
| Vietnamese, 15 px | 0.8 % |
| English, 28 px | 0 % |
| Vietnamese, light on dark / grey on grey / turned 2 degrees | 0.4 % |
| Vietnamese, 11 px | 2.2 % |

**These are clean, computer-drawn lines in one font.** Screenshots come close to them. Photos of
paper with shadows, folds or a slant, decorative fonts, text over busy pictures and handwriting
are read much worse, and were not measured. A sideways picture must be rotated upright in the
viewer first; the scanner flattens a page before reading it. Apple's and Windows' engines were
not measured.

## What the screens keep, and privacy

- The words read for "Copy text" live in memory while the viewer or the dialog shows them; the
  lock and sign-out drop them.
- Where copying a photo is stopped (block sharing), so is reading it.
- Nothing read is written to a log.

## Search by the words in photos

"Find photos by their text" (Settings > General) is **off by default**. While on, photos are
read one at a time and their words are kept with the message's ids, sender and time in
`<data>/ocr-index/<uid>.json` (at most 5000 photos of 2000 characters each). The file is
sealed like the other files zalor keeps when the account has a key, else it is plain and 0600.
Search marks such results with a picture sign.

Which photos, always from what is on the device (nothing is downloaded for this):

- a picture the app loads to show, soon after;
- the other photos of the messages it has loaded (the recent ones of each chat), from the
  media cache, while you have not used the app for 20 seconds, 2 seconds apart, not on a
  battery saver or metered connection where zalor can tell, and not while paused (the line and
  the button are under the switch). Older history that is not loaded is not read.

A chat bubble shows a thumbnail. Measured with Tesseract 5 `vie` on computer-drawn text,
JPEG quality 70, 41 words:

| Letter height in the reduced picture | Characters wrong | Words found |
|---|---|---|
| 12 px and more | under 1% | 39 to 41 |
| 10 px | 3% | 36 |
| 7 px | 13 to 33% | 17 to 24 |
| under 5 px | 81% | 0 |

So a thumbnail is read when its long side is at least 480 px; a smaller one is left, and when the
full picture is on the device it is read and replaces what the thumbnail gave. How large Zalo's
thumbnails are was not checked against live Zalo.

- Removed with the message (recall, delete for me, a deleted chat), with "delete history", by
  the history's age limit, and by sign-out. Turning the setting off erases the file.
- While the file is sealed and its key is not there yet, what is removed is noted beside it
  (`<uid>.gone.json`: chat and message ids or a time, no words, not sealed) and applied when the
  file is read, also in a later run. "Delete history" removes the file at once; that needs no key.
- After "delete history" the background work does not read the photos of the messages loaded
  then. A picture shown again is read again; so may be, after a restart, one still in the media
  cache of a message loaded again.
- Photos of disappearing messages and of chats with block sharing are never taken; a chat that
  turns block sharing on loses its entries. Hidden chats do not show in results.
- The history's size limit does not shorten this list (its own limit does): words of a message the size limit dropped from the history can still be found.

## The Flatpak

The package builds its own Tesseract 5.5.6 with `vie` and `eng` (`packaging/flatpak`), so "Copy
text" works there with nothing installed on the host: the sandbox cannot run the host's. About
11 MB installed (libraries 5.9 MB, models 4.6 MB). Licences: Leptonica BSD-2-Clause, Tesseract
and tessdata_fast Apache-2.0; their texts are in the package. No new permission; one variable
names the models' folder.

With the same build options outside the Flatpak and the same models, 15 px Vietnamese of the
test pictures was 0.8% wrong with Tesseract 5.3.4, 5.4.1, 5.5.0 and 5.5.6, and 3.9% with 5.5.1
(the other pictures read alike): the version made the difference, not the models or the options.
Read the test pictures again (`ZALOR_TESSERACT=... cargo test -p zalor-ocr --test recognise --
--nocapture`) before taking a new version.

The Flatpak was built and installed on GitHub with Tesseract 5.5.1, and read the drawn pictures
inside the sandbox (not real photos): the same figures, 3.9% for 15 px Vietnamese included. With
5.5.6, which the manifest names now, the Flatpak has not been built yet.

## Size

The Linux x86_64 release binary grew by 0.22 MB with all of this (80.78 MB before, 81.00 MB
after). Tesseract is not inside it.
