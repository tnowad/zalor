//! Call lines in the window's language: "Outgoing call · 1:05", "Missed video call", ... The
//! model keeps a call as a [`CallRecord`] (its preview text is the record's compact form,
//! [`CallRecord::marker`]); this turns either into text.

use zalor_model::{CallOutcome, CallRecord, format_duration};

use crate::i18n::{t, tf};

/// The line for `record`.
pub fn describe(record: &CallRecord) -> String {
    let (outgoing, video) = (record.outgoing, record.video);
    let what =
        |out: &'static str, inc: &'static str, out_video: &'static str, in_video: &'static str| {
            t(match (outgoing, video) {
                (true, false) => out,
                (false, false) => inc,
                (true, true) => out_video,
                (false, true) => in_video,
            })
        };
    let dir = what(
        "callline.outgoing",
        "callline.incoming",
        "callline.outgoing_video",
        "callline.incoming_video",
    );
    let then = |suffix: &str| format!("{dir} · {suffix}");
    match &record.outcome {
        CallOutcome::Completed => then(&format_duration(record.duration_s)),
        CallOutcome::Missed => t(if video {
            "callline.missed_video"
        } else {
            "callline.missed"
        })
        .to_owned(),
        CallOutcome::Declined => t(if video {
            "callline.declined_video"
        } else {
            "callline.declined"
        })
        .to_owned(),
        CallOutcome::PeerDeclined => then(t("callline.s_declined")),
        CallOutcome::NoAnswer => then(t("callline.s_no_answer")),
        CallOutcome::Cancelled => then(t("callline.s_cancelled")),
        CallOutcome::Busy => then(t("callline.s_busy")),
        CallOutcome::Failed(why) => then(&tf("callline.s_failed", &[("why", why)])),
    }
}

/// A preview text (a chat-list line, a notification) with the markers the model keeps in it
/// turned into the window's language; other text is returned as it is.
pub fn localize(preview: &str) -> String {
    match CallRecord::from_marker(preview) {
        Some(record) => describe(&record),
        None => preview.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, with_lang};

    fn record(outgoing: bool, video: bool, outcome: CallOutcome, secs: u32) -> CallRecord {
        CallRecord {
            outgoing,
            video,
            outcome,
            duration_s: secs,
        }
    }

    #[test]
    fn lines_follow_the_language() {
        let done = record(true, false, CallOutcome::Completed, 65);
        assert_eq!(
            with_lang(Lang::En, || describe(&done)),
            "Outgoing call · 1:05"
        );
        assert!(with_lang(Lang::Vi, || describe(&done)).ends_with("1:05"));
        assert_ne!(
            with_lang(Lang::En, || describe(&done)),
            with_lang(Lang::Vi, || describe(&done))
        );
        let missed = record(false, true, CallOutcome::Missed, 0);
        assert_eq!(
            with_lang(Lang::En, || describe(&missed)),
            "Missed video call"
        );
    }

    #[test]
    fn every_outcome_has_a_line_in_both_languages() {
        let outcomes = [
            CallOutcome::Completed,
            CallOutcome::Missed,
            CallOutcome::Declined,
            CallOutcome::PeerDeclined,
            CallOutcome::NoAnswer,
            CallOutcome::Cancelled,
            CallOutcome::Busy,
            CallOutcome::Failed("x".into()),
        ];
        for lang in [Lang::En, Lang::Vi] {
            for outcome in &outcomes {
                for (outgoing, video) in
                    [(true, false), (false, false), (true, true), (false, true)]
                {
                    let line = with_lang(lang, || {
                        describe(&record(outgoing, video, outcome.clone(), 3))
                    });
                    assert!(!line.contains("callline."), "{line}");
                }
            }
        }
    }

    #[test]
    fn previews_are_localized_and_other_text_is_left_alone() {
        let r = record(false, false, CallOutcome::Missed, 0);
        let marker = r.marker();
        assert_eq!(CallRecord::from_marker(&marker), Some(r));
        assert_eq!(with_lang(Lang::En, || localize(&marker)), "Missed call");
        assert_eq!(localize("hello"), "hello");
        assert_eq!(localize("[Call] nonsense"), "[Call] nonsense");
    }

    #[test]
    fn a_failed_call_keeps_its_reason_on_one_line() {
        let r = record(true, true, CallOutcome::Failed("a\nb: c".into()), 0);
        let back = CallRecord::from_marker(&r.marker()).unwrap();
        assert_eq!(back.outcome, CallOutcome::Failed("a b: c".into()));
    }
}
