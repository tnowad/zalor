//! Auto reply in the demo backend: rules kept in memory, every change succeeds.

use std::sync::Arc;

use zalor_model::ClientEvent;
use zalor_model::auto_reply::{AutoReplyCommand, AutoReplyEvent, AutoReplyRule};

use crate::fake::Shared;

fn apply(rules: &mut Vec<AutoReplyRule>, command: &AutoReplyCommand) {
    match command {
        AutoReplyCommand::Load => {}
        AutoReplyCommand::Save(rule) => {
            let mut rule = rule.clone();
            if let Some(slot) = rules.iter_mut().find(|r| r.id == rule.id && r.id.is_some()) {
                *slot = rule;
            } else {
                let last = rules
                    .iter()
                    .filter_map(|r| r.id.as_deref()?.parse::<u64>().ok())
                    .max()
                    .unwrap_or(0);
                rule.id = Some((last + 1).to_string());
                rules.push(rule);
            }
        }
        AutoReplyCommand::Delete(id) => rules.retain(|r| r.id.as_deref() != Some(id)),
    }
}

pub(super) fn command(shared: &Arc<Shared>, command: &AutoReplyCommand) {
    let mut rules = shared
        .auto_replies
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    apply(&mut rules, command);
    shared.emit(ClientEvent::AutoReply(AutoReplyEvent::Loaded(
        rules.clone(),
    )));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_created_changed_and_removed() {
        let mut rules = Vec::new();
        let mut rule = AutoReplyRule {
            content: "a".into(),
            ..AutoReplyRule::default()
        };
        apply(&mut rules, &AutoReplyCommand::Save(rule.clone()));
        apply(&mut rules, &AutoReplyCommand::Save(rule.clone()));
        apply(&mut rules, &AutoReplyCommand::Delete("1".into()));
        rule.id = Some("2".into());
        rule.content = "b".into();
        apply(&mut rules, &AutoReplyCommand::Save(rule));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].content, "b");
    }
}
