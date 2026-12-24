//! Login flows: QR login (with the trusted-device variant, `trust`) and, behind
//! `unverified-api`, phone number and password (`password`).

#[cfg(feature = "unverified-api")]
pub mod password;
pub mod qr;
#[cfg(feature = "unverified-api")]
pub mod reset;
pub mod trust;

#[cfg(all(test, feature = "unverified-api"))]
mod trust_flow_tests;

pub use qr::{LoginResult, QrCode, QrEvent, QrLogin, QrOptions, QrOutcome, QrState, Step};
