//! What a failed send means for a queued message. The send paths report their failure as text;
//! this reads it, and takes anything it does not know for a refusal, which only the user
//! repeats.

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

/// Reads a failure reason: [`zalo_client::Error`]'s text, or one of the backend's own.
pub(in crate::real) fn classify(reason: &str) -> Outcome {
    use zalor_ui::i18n::t;
    if reason == "cancelled" {
        return Outcome::Cancelled;
    }
    // The server answered, and said no. Its words are not looked into.
    if reason.starts_with("Zalo error") {
        return Outcome::Refused(reason.to_owned());
    }
    // No connection was made, so nothing was said on it.
    if reason.contains("transport: connect:")
        || reason.starts_with("session expired")
        || reason == t("err.e2ee_offline")
    {
        return Outcome::NotSent;
    }
    let lost = reason.contains("transport:")
        || reason.contains("HTTP 5")
        || reason.contains("malformed response")
        || reason.contains("json:")
        || reason == t("err.no_message_id");
    if lost {
        Outcome::Lost
    } else {
        Outcome::Refused(reason.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use zalo_client::Error;
    use zalo_client::http::TransportError;

    use super::*;

    /// Against the text the client really gives, so that a change there cannot quietly turn a
    /// lost answer into one that is sent again.
    #[test]
    fn only_a_connection_never_made_is_sent_again_by_itself() {
        let of = |e: Error| classify(&e.to_string());
        let connect = Error::from(TransportError::Connect("refused".into()));
        assert_eq!(of(connect), Outcome::NotSent);
        for lost in [
            Error::from(TransportError::Timeout),
            Error::from(TransportError::Other("reset".into())),
            Error::Http {
                status: 502,
                body: String::new(),
            },
            Error::Envelope("cut off".into()),
        ] {
            assert_eq!(of(lost), Outcome::Lost);
        }
        for refused in [
            Error::api(216, "blocked", None),
            Error::api(1, "transport: connect: a server's words", None),
            Error::Http {
                status: 403,
                body: String::new(),
            },
        ] {
            assert!(matches!(of(refused), Outcome::Refused(_)));
        }
        assert_eq!(of(Error::api(600, "out", None)), Outcome::NotSent);
    }
}
