//! Apple Vision (`VNRecognizeTextRequest`), part of macOS. Vietnamese is used only when the
//! system says it supports it (asked at start).
//!
//! The picture is handed over as a PNG in memory.

use std::io::Cursor;
use std::time::Instant;

use image::GrayImage;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSRange, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use crate::engine::{Cancel, Engine, Error, Info, Picture, run_apart};
use crate::page::{Line, Page, Rect, Word};

const MAX_LINES: usize = 5_000;

/// What an `NSError` says. It names no content of the picture.
fn said(e: &NSError) -> String {
    format!("{} {}: {}", e.domain(), e.code(), e.localizedDescription())
}

fn png(grey: &GrayImage) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    grey.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .map_err(|e| Error::Engine(format!("PNG: {e}")))?;
    Ok(bytes)
}

pub(crate) struct Vision {
    /// The system's identifiers to ask for, Vietnamese first when there is one.
    languages: Vec<String>,
}

impl Vision {
    pub(crate) fn find() -> Option<Self> {
        autoreleasepool(|_| {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            // SAFETY: a request made here and used on this thread only.
            #[expect(unsafe_code, reason = "Vision's bindings")]
            let supported =
                unsafe { request.supportedRecognitionLanguagesAndReturnError() }.ok()?;
            let supported: Vec<String> = supported.iter().map(|s| s.to_string()).collect();
            let mut languages: Vec<String> = ["vi", "en"]
                .iter()
                .filter_map(|want| {
                    supported
                        .iter()
                        .find(|s| s.split('-').next() == Some(*want))
                        .cloned()
                })
                .collect();
            if languages.is_empty() {
                languages = supported.into_iter().take(1).collect();
            }
            (!languages.is_empty()).then_some(Self { languages })
        })
    }
}

impl Engine for Vision {
    fn info(&self) -> Info {
        Info {
            name: "Apple Vision",
            vietnamese: self.languages.iter().any(|l| l.starts_with("vi")),
        }
    }

    // A running request is not interrupted: it is left behind at the deadline.
    fn read(&self, picture: &Picture, cancel: &Cancel, deadline: Instant) -> Result<Page, Error> {
        let picture = Picture {
            grey: picture.grey.clone(),
        };
        let languages = self.languages.clone();
        run_apart(cancel, deadline, move || Self { languages }.run(&picture))
    }
}

impl Vision {
    fn run(&self, picture: &Picture) -> Result<Page, Error> {
        let (width, height) = picture.grey.dimensions();
        let png = png(&picture.grey)?;
        autoreleasepool(|_| {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            request.setUsesLanguageCorrection(true);
            let languages: Vec<Retained<NSString>> = self
                .languages
                .iter()
                .map(|l| NSString::from_str(l))
                .collect();
            request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
            let handler = VNImageRequestHandler::initWithData_options(
                VNImageRequestHandler::alloc(),
                &NSData::with_bytes(&png),
                &NSDictionary::new(),
            );
            let base: &VNRequest = &request;
            handler
                .performRequests_error(&NSArray::from_slice(&[base]))
                .map_err(|e| Error::Engine(format!("Vision: {}", said(&e))))?;
            let mut page = Page::default();
            for seen in request.results().iter().flatten().take(MAX_LINES) {
                let Some(best) = seen.topCandidates(1).firstObject() else {
                    continue;
                };
                let text = best.string().to_string();
                let mut line = Line::default();
                // Each word's box, asked by its place in the line (UTF-16 units).
                let mut at = 0;
                for piece in text.split(' ') {
                    let len = piece.encode_utf16().count();
                    if len > 0 {
                        // SAFETY: the range lies inside the candidate's own string.
                        #[expect(unsafe_code, reason = "Vision's bindings")]
                        let found =
                            unsafe { best.boundingBoxForRange_error(NSRange::new(at, len)) };
                        if let Ok(found) = found {
                            // SAFETY: reading a property of the observation just made.
                            #[expect(unsafe_code, reason = "Vision's bindings")]
                            let b = unsafe { found.boundingBox() };
                            // Fractions with the origin at the bottom left.
                            let (w, h) = (f64::from(width), f64::from(height));
                            line.words.push(Word {
                                text: piece.to_owned(),
                                rect: Rect::pixels(
                                    b.origin.x * w,
                                    (1.0 - b.origin.y - b.size.height) * h,
                                    b.size.width * w,
                                    b.size.height * h,
                                    width,
                                    height,
                                ),
                            });
                        }
                    }
                    at += len + 1;
                }
                if !line.words.is_empty() {
                    page.lines.push(line);
                }
            }
            Ok(page)
        })
    }
}
