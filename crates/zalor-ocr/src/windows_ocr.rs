//! `Windows.Media.Ocr`, part of Windows. Microsoft publishes no Vietnamese model for it
//! (`docs/ocr.md`), so it reads Vietnamese without most of its marks: used only when no
//! Tesseract with Vietnamese is installed, and the app says so.

use std::time::Instant;

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::engine::{Cancel, Engine, Error, Info, Picture};
use crate::page::{Line, Page, Rect, Word};

const MAX_LINES: usize = 5_000;

pub(crate) struct Windows {
    vietnamese: bool,
}

/// The engine for the user's languages.
fn engine() -> windows::core::Result<OcrEngine> {
    OcrEngine::TryCreateFromUserProfileLanguages()
}

impl Windows {
    pub(crate) fn find() -> Option<Self> {
        let engine = engine().ok()?;
        let tag = engine.RecognizerLanguage().ok()?.LanguageTag().ok()?;
        Some(Self {
            vietnamese: tag.to_string_lossy().starts_with("vi"),
        })
    }

    fn run(picture: &Picture) -> windows::core::Result<Page> {
        let engine = engine()?;
        let mut grey = picture.grey.clone();
        // It refuses pictures with a side over its own limit.
        let most = OcrEngine::MaxImageDimension()?.max(1);
        let long = grey.width().max(grey.height());
        if long > most {
            let side = |s: u32| (u64::from(s) * u64::from(most) / u64::from(long)).max(1) as u32;
            grey = image::imageops::thumbnail(&grey, side(grey.width()), side(grey.height()));
        }
        let (width, height) = grey.dimensions();
        let writer = DataWriter::new()?;
        writer.WriteBytes(grey.as_raw())?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Gray8,
            width.cast_signed(),
            height.cast_signed(),
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut page = Page::default();
        for found in result.Lines()?.into_iter().take(MAX_LINES) {
            let mut line = Line::default();
            for word in found.Words()? {
                let r = word.BoundingRect()?;
                line.words.push(Word {
                    text: word.Text()?.to_string_lossy(),
                    rect: Rect::pixels(
                        r.X.into(),
                        r.Y.into(),
                        r.Width.into(),
                        r.Height.into(),
                        width,
                        height,
                    ),
                });
            }
            page.lines.push(line);
        }
        Ok(page)
    }
}

impl Engine for Windows {
    fn info(&self) -> Info {
        Info {
            name: "Windows",
            vietnamese: self.vietnamese,
        }
    }

    // A running recognition is not interrupted: cancel and the deadline are looked at around it.
    fn read(&self, picture: &Picture, cancel: &Cancel, deadline: Instant) -> Result<Page, Error> {
        let page = Self::run(picture)
            .map_err(|e| Error::Engine(format!("Windows OCR: {:#x}", e.code().0)))?;
        if cancel.is_cancelled() {
            Err(Error::Cancelled)
        } else if Instant::now() > deadline {
            Err(Error::TimedOut)
        } else {
            Ok(page)
        }
    }
}
