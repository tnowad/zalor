//! `commandId -> {domain type, path}`, from DLMS module `675T`
//! (`docs/re/pc-network.md` §1.3 and Appendix A).
//!
//! The bulk of the table is generated into `endpoints_table.rs` by
//! `tools/gen_endpoints.py`. The command id is only used for `QoS` logging by
//! the official client; it is not sent on the wire.

use crate::hosts::DomainType;

#[path = "endpoints_table.rs"]
mod table;

/// One row of the command table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub command_id: u32,
    pub domain: DomainType,
    /// Path relative to the active host of `domain`, starting with `/`.
    pub path: &'static str,
}

/// All Appendix A rows, in doc order (426 rows; 12160 appears twice).
pub fn all() -> &'static [Endpoint] {
    table::TABLE
}

/// Looks up a command id. The doc lists 12160 under both `GROUP_BOARD` and
/// `LABEL`; like a JS object literal that assigns a key twice, the last row
/// wins.
pub fn by_command(command_id: u32) -> Option<&'static Endpoint> {
    table::TABLE
        .iter()
        .rev()
        .find(|e| e.command_id == command_id)
}

/// Looks up the first row for a domain type and path.
pub fn by_path(domain: DomainType, path: &str) -> Option<&'static Endpoint> {
    table::TABLE
        .iter()
        .find(|e| e.domain == domain && e.path == path)
}

/// Command ids used directly by this crate. The `aext` ones are not part of
/// Appendix A; they come from §4.2 of the doc.
pub mod cmd {
    pub const REQQR: u32 = 11133;
    pub const GET_LOGIN_INFO: u32 = 11134;
    pub const LOGOUT: u32 = 11135;
    pub const GET_SERVER_INFO: u32 = 11323;
    pub const KEEPALIVE: u32 = 11770;
    /// `{aext}/api/session/kickout-info`.
    pub const KICKOUT_INFO: u32 = 15300;
    /// `{aext}/api/exta/rnw` (renew session).
    pub const RENEW_SESSION: u32 = 15301;
    /// `{aext}/api/devices/linked`.
    pub const DEVICES_LINKED: u32 = 15302;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_doc_counts() {
        assert_eq!(all().len(), 426);
        let auth = all()
            .iter()
            .filter(|e| e.domain == DomainType::Auth)
            .count();
        assert_eq!(auth, 38);
        assert!(all().iter().all(|e| e.path.starts_with('/')));
    }

    #[test]
    fn login_commands() {
        let e = by_command(cmd::REQQR).unwrap();
        assert_eq!((e.domain, e.path), (DomainType::Auth, "/api/login/reqqr"));
        let e = by_command(cmd::GET_LOGIN_INFO).unwrap();
        assert_eq!(e.path, "/api/login/getLoginInfo");
        let e = by_command(cmd::GET_SERVER_INFO).unwrap();
        assert_eq!(e.path, "/api/login/getServerInfo");
        let e = by_command(cmd::KEEPALIVE).unwrap();
        assert_eq!((e.domain, e.path), (DomainType::Chat, "/keepalive"));
        assert_eq!(
            by_path(DomainType::Chat, "/api/message/sms").map(|e| e.command_id),
            Some(11151)
        );
    }

    #[test]
    fn duplicate_resolves_to_last_row() {
        let rows: Vec<_> = all().iter().filter(|e| e.command_id == 12160).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(by_command(12160).unwrap().domain, DomainType::Label);
        let mut ids: Vec<u32> = all().iter().map(|e| e.command_id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 425);
    }
}
