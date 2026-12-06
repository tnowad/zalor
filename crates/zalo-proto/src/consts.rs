//! Client identification constants sent as `zpw_ver` / `zpw_type` (query) and
//! `client_version` / `type` (signed login params).
//!
//! Source: `docs/re/pc-network.md` §2.1, read from Zalo PC 26.11.20 `main.js`
//! (`getClientVersion(){return 698}` and module `iqBP`,
//! `case"LINUX":return 25`).
//!
//! Disagreement with the prior art (`docs/re/prior-art.md` §6.1): the
//! third-party clients (zca-js, ctdozlite, zcago) all send `zpw_type = 30`
//! (the web bundle's `apiType`; 31 for the `embed` bundle) and claim Zalo PC
//! sends the same. The 26.11.20 desktop build overrides the bundle default
//! from the renderer URL query (`type`), using the per-OS values below; 30/31
//! are only the bundle defaults. We follow the official client. The prior art
//! also tops out at `zpw_ver = 697` (ctdozlite); 698 is newer, not a conflict.
//! The first real capture (`docs/re/capture-2026-12-06-qr-login.md`) confirms
//! `zpw_type = 25` and `zpw_ver = 698` from a Linux install.

/// `zpw_ver` / `client_version` of Zalo PC 26.11.20.
pub const ZPW_VER: u32 = 698;

/// `zpw_type` / `type`: the desktop client's OS code (`main.js` module `iqBP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ZpwType {
    /// `process.platform == "darwin"`.
    Mac = 23,
    /// `win32`.
    Windows = 24,
    /// `linux`. The 2026-12-06 capture of a zalo-for-linux install shows 25
    /// on the wire (`type`, `zpw_type`, and the `ZaloPC-linux-25v698` user
    /// agent). zalo-for-linux's `patch-db-cross-v4.js` says it may switch the
    /// platform id to 23 (macOS), but that rewrite was not in effect there.
    Linux = 25,
}

impl ZpwType {
    /// The numeric wire value.
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// Inverse of [`Self::code`].
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            23 => Some(Self::Mac),
            24 => Some(Self::Windows),
            25 => Some(Self::Linux),
            _ => None,
        }
    }
}

impl From<ZpwType> for u32 {
    fn from(t: ZpwType) -> Self {
        t.code()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_pc_network_doc() {
        assert_eq!(ZPW_VER, 698);
        assert_eq!(ZpwType::Mac.code(), 23);
        assert_eq!(ZpwType::Windows.code(), 24);
        assert_eq!(ZpwType::Linux.code(), 25);
        for t in [ZpwType::Mac, ZpwType::Windows, ZpwType::Linux] {
            assert_eq!(ZpwType::from_code(t.into()), Some(t));
        }
        assert_eq!(ZpwType::from_code(30), None);
    }
}
