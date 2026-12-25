//! The check's report and the results kept between visits. Fixed words, numbers and the
//! device's model and system only: nothing of an account can get in.

use std::fmt::Write as _;

use super::{Outcome, Step};

/// The file the results are kept in, so that they survive the app being closed (the reminder
/// step asks for that).
pub(super) const KEPT: &str = "device-check";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Results(pub(super) Vec<(Step, Outcome, String)>);

impl Results {
    pub(super) fn get(&self, step: Step) -> Option<(Outcome, &str)> {
        self.0
            .iter()
            .find(|r| r.0 == step)
            .map(|r| (r.1, r.2.as_str()))
    }

    pub(super) fn set(&mut self, step: Step, outcome: Outcome, measured: String) {
        self.0.retain(|r| r.0 != step);
        self.0.push((step, outcome, measured));
    }

    pub(super) fn write(&self) -> String {
        let mut out = String::new();
        for (step, outcome, measured) in &self.0 {
            let _ = writeln!(out, "{}\t{}\t{measured}", step.key(), outcome.word());
        }
        out
    }

    pub(super) fn read(text: &str) -> Self {
        let mut results = Self::default();
        for line in text.lines().take(Step::ALL.len()) {
            let mut fields = line.splitn(3, '\t');
            let step = fields
                .next()
                .and_then(|k| Step::ALL.into_iter().find(|s| s.key() == k));
            let outcome = fields.next().and_then(Outcome::read);
            if let (Some(step), Some(outcome)) = (step, outcome) {
                let measured = fields.next().unwrap_or("").chars().take(200).collect();
                results.set(step, outcome, measured);
            }
        }
        results
    }
}

/// The report of `steps`, the ones offered here.
pub(super) fn build(system: &str, steps: &[Step], results: &Results) -> String {
    let mut out = format!(
        "zalor device check\nzalor {}\n{system}\n\n",
        env!("CARGO_PKG_VERSION")
    );
    let mut failed = Vec::new();
    for &step in steps {
        let (outcome, measured) = results
            .get(step)
            .map_or(("not tried", ""), |(o, m)| (o.word(), m));
        let _ = write!(out, "{}: {outcome}", step.heading());
        if !measured.is_empty() {
            let _ = write!(out, " ({measured})");
        }
        out.push('\n');
        if outcome == Outcome::Failed.word() {
            failed.push(step);
        }
    }
    if !failed.is_empty() {
        out.push_str("\nFor what failed, see docs/live-checks.md, \"Check this device\":\n");
        for step in failed {
            let _ = writeln!(out, "- {}", step.heading());
        }
    }
    out
}
