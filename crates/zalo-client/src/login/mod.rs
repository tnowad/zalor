//! Login flows. Only QR login exists so far (with the trusted-device variant, `trust`); password login
//! (`loginByPasswv2`) and session renewal (`/api/exta/rnw`) come later.

pub mod qr;
pub mod trust;

#[cfg(all(test, feature = "unverified-api"))]
mod trust_flow_tests;

pub use qr::{LoginResult, QrCode, QrEvent, QrLogin, QrOptions, QrOutcome, QrState, Step};
