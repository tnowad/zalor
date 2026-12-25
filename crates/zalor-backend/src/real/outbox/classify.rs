//! What a failed send means for a queued message. The send paths note zalo-client's typed
//! error ([`super::Outbox::note`]) before they report the failure as text.

/// How a send ended when it did not end well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::real) enum Outcome {
    /// It certainly did not reach the server: sent again by itself.
    NotSent,
    /// It may have arrived.
    Lost,
    /// No, with the reason.
    Refused(String),
    /// The user stopped it.
    Cancelled,
}

impl Outcome {
    /// Of a batch's failures, the one that decides what happens to the rest: the most careful.
    pub(super) fn outranks(&self, other: &Self) -> bool {
        let rank = |o: &Self| match o {
            Self::NotSent => 0,
            Self::Cancelled => 1,
            Self::Refused(_) => 2,
            Self::Lost => 3,
        };
        rank(self) > rank(other)
    }
}

/// What zalo-client's error says of a send: told by its kind, never by its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::real) struct Noted {
    pub outcome: Kind,
    /// It may be a limit of the server: what else waits is not sent on top of it.
    pub limit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) enum Kind {
    NotSent,
    Lost,
    Refused,
    Cancelled,
}

/// Anything that does not certainly say no, or that nothing left, is [`Kind::Lost`]: only the
/// user sends such a message again.
pub(in crate::real) fn of_error(e: &zalo_client::Error) -> Noted {
    use zalo_client::Error;
    use zalo_client::http::TransportError;
    let noted = |outcome, limit| Noted { outcome, limit };
    if zalo_client::api::upload::is_cancelled(e) {
        return noted(Kind::Cancelled, false);
    }
    match e {
        // No connection was made, so nothing was said on it; a session the server calls
        // expired had its request turned away.
        Error::Transport(TransportError::Connect(_)) | Error::SessionExpired { .. } => {
            noted(Kind::NotSent, false)
        }
        // The server answered, and said no. Which codes are its limits is not known
        // (docs/re), so any of them may be one.
        Error::Api { .. } | Error::Http { status: 429, .. } => noted(Kind::Refused, true),
        Error::Http { status, .. } if (400..500).contains(status) && *status != 408 => {
            noted(Kind::Refused, false)
        }
        _ => noted(Kind::Lost, false),
    }
}

/// Reads a failure that came with no [`Noted`]: the backend's own reasons for not sending.
/// Anything else is unclear, and so lost.
pub(in crate::real) fn by_reason(reason: &str) -> Outcome {
    use zalor_ui::i18n::t;
    if reason == "cancelled" {
        return Outcome::Cancelled;
    }
    if reason == t("err.e2ee_offline") {
        return Outcome::NotSent;
    }
    let ours = [
        super::FILE_GONE,
        super::WAS_ENCRYPTED,
        super::BLOCKED,
        super::LEFT,
        super::ASK,
        crate::real::e2ee::attach::TURNED_ON,
        crate::real::e2ee::trust::OFF_UNCONFIRMED,
        crate::real::e2ee::trust::NOT_LISTED_YET,
        crate::real::e2ee::trust::STATE_UNKNOWN,
        t("err.no_such_conv"),
    ];
    if ours.contains(&reason) {
        Outcome::Refused(reason.to_owned())
    } else {
        Outcome::Lost
    }
}

#[cfg(test)]
mod tests {
    use zalo_client::Error;
    use zalo_client::http::TransportError;

    use super::*;

    #[test]
    fn only_certain_answers_are_not_lost() {
        let kind = |e: &Error| of_error(e).outcome;
        for not_sent in [
            Error::Transport(TransportError::Connect("refused".into())),
            Error::api(600, "out", None),
        ] {
            assert_eq!(kind(&not_sent), Kind::NotSent, "{not_sent}");
        }
        for lost in [
            Error::Transport(TransportError::Timeout),
            Error::Transport(TransportError::Other("reset".into())),
            Error::Http {
                status: 502,
                body: String::new(),
            },
            Error::Http {
                status: 408,
                body: String::new(),
            },
            Error::Envelope("cut off".into()),
            Error::Login("?".into()),
        ] {
            assert_eq!(kind(&lost), Kind::Lost, "{lost}");
        }
        for (refused, limit) in [
            (Error::api(216, "blocked", None), true),
            (
                Error::api(1, "transport: connect: a server's words", None),
                true,
            ),
            (
                Error::Http {
                    status: 429,
                    body: String::new(),
                },
                true,
            ),
            (
                Error::Http {
                    status: 403,
                    body: String::new(),
                },
                false,
            ),
        ] {
            assert_eq!(
                of_error(&refused),
                Noted {
                    outcome: Kind::Refused,
                    limit
                }
            );
        }
        assert_eq!(by_reason("e2ee: something went wrong"), Outcome::Lost);
        assert_eq!(by_reason("cancelled"), Outcome::Cancelled);
        assert!(matches!(
            by_reason("outbox.reason_file_gone"),
            Outcome::Refused(_)
        ));
    }
}
