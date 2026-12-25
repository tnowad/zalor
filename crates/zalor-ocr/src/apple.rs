//! Apple Vision (`VNRecognizeTextRequest`), part of macOS. Vietnamese is used only when the
//! system says it supports it (asked at start).
//!
//! The picture is handed over as a PNG in memory. [`probe`] tries the other ways too, so that
//! one run on a Mac says which work.

use std::io::Cursor;
use std::time::Instant;

use image::GrayImage;

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSRange, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use crate::engine::{Cancel, Engine, Error, Info, Picture, run_apart};
use crate::page::{Line, Page, Rect, Word};

const MAX_LINES: usize = 5_000;

/// How the pixels reach Vision.
#[derive(Clone, Copy)]
enum Hand {
    Png,
    Pgm,
    Bmp,
    CgImage,
}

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

/// The binary greyscale format of netpbm: a header, then the pixels.
fn pgm(grey: &GrayImage) -> Vec<u8> {
    let mut bytes = format!("P5\n{} {}\n255\n", grey.width(), grey.height()).into_bytes();
    bytes.extend_from_slice(grey.as_raw());
    bytes
}

/// An 8-bit BMP with a grey palette, rows from the bottom and padded to four bytes.
fn bmp(grey: &GrayImage) -> Vec<u8> {
    let (width, height) = grey.dimensions();
    let row = (width as usize).next_multiple_of(4);
    let pixels = 14 + 40 + 256 * 4;
    let size = pixels + row * height as usize;
    let word = |v: usize| u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    for v in [size, 0, pixels, 40, width as usize, height as usize] {
        b.extend_from_slice(&word(v));
    }
    b.extend_from_slice(&[1, 0, 8, 0]);
    for v in [0, row * height as usize, 2835, 2835, 256, 256] {
        b.extend_from_slice(&word(v));
    }
    for level in 0..=u8::MAX {
        b.extend_from_slice(&[level, level, level, 0]);
    }
    for line in grey.as_raw().chunks(width as usize).rev() {
        b.extend_from_slice(line);
        b.resize(b.len() + row - line.len(), 0);
    }
    b
}

fn handler(grey: &GrayImage, hand: Hand) -> Result<Retained<VNImageRequestHandler>, Error> {
    let options = NSDictionary::new();
    let bytes = match hand {
        Hand::Png => png(grey)?,
        Hand::Pgm => pgm(grey),
        Hand::Bmp => bmp(grey),
        Hand::CgImage => {
            let missing = |what: &str| Error::Engine(format!("CoreGraphics gave no {what}"));
            let data = CFData::from_bytes(grey.as_raw());
            let provider = CGDataProvider::with_cf_data(Some(&data)).ok_or(missing("provider"))?;
            let space = CGColorSpace::new_device_gray().ok_or(missing("colour space"))?;
            let width = grey.width() as usize;
            // SAFETY: no decode array; the provider holds `height` rows of `width` bytes.
            #[expect(unsafe_code, reason = "CoreGraphics' bindings")]
            let image = unsafe {
                CGImage::new(
                    width,
                    grey.height() as usize,
                    8,
                    8,
                    width,
                    Some(&space),
                    // No alpha, default byte order.
                    CGBitmapInfo(0),
                    Some(&provider),
                    std::ptr::null(),
                    false,
                    CGColorRenderingIntent::RenderingIntentDefault,
                )
            }
            .ok_or(missing("image"))?;
            // SAFETY: an image made here, and no options.
            #[expect(unsafe_code, reason = "Vision's bindings")]
            let handler = unsafe {
                VNImageRequestHandler::initWithCGImage_options(
                    VNImageRequestHandler::alloc(),
                    &image,
                    &options,
                )
            };
            return Ok(handler);
        }
    };
    Ok(VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(&bytes),
        &options,
    ))
}

/// Reads `grey` with each way of handing it over: its name, and the text or the error.
pub(crate) fn probe(grey: &GrayImage) -> Vec<(&'static str, Result<String, String>)> {
    let Some(vision) = Vision::find() else {
        return Vec::new();
    };
    [
        ("PNG through initWithData", Hand::Png),
        ("PGM through initWithData", Hand::Pgm),
        ("BMP through initWithData", Hand::Bmp),
        ("grey CGImage", Hand::CgImage),
    ]
    .into_iter()
    .map(|(name, hand)| {
        let read = vision.read_as(grey, hand);
        (name, read.map(|p| p.text()).map_err(|e| e.to_string()))
    })
    .collect()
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
        run_apart(cancel, deadline, move || {
            Self { languages }.read_as(&picture.grey, Hand::Png)
        })
    }
}

impl Vision {
    fn read_as(&self, grey: &GrayImage, hand: Hand) -> Result<Page, Error> {
        let (width, height) = grey.dimensions();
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
            let handler = handler(grey, hand)?;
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
