//! "Turn off call notifications from friends" (Zalo Android's muted callers): their calls make no
//! ringtone and no notification. The call still shows in the window. Kept on this device.

use std::sync::Arc;

use egui::{Id, Ui};
use zalor_model::text::matches_search;
use zalor_model::{State, UserId, direct_conv_id};

use crate::app_prefs::AppPrefs;
use crate::components::button::Button;
use crate::components::list_row::ListRow;
use crate::components::text_field::{FieldStyle, TextField};
use crate::i18n::{t, tf};
use crate::picker::{self, PickAvatar, PickRow};

/// Zalo Android's limit.
pub(crate) const MAX_MUTED_CALLERS: usize = 100;

/// The picker while it is open.
#[derive(Clone, Default)]
struct Adding {
    open: bool,
    search: String,
}

/// The account's known people matching `search`, by name, keyed by their 1-1 conversation.
fn rows(state: &State, search: &str) -> Vec<PickRow> {
    let me = state.account().map(|a| &a.user_id);
    let mut rows: Vec<PickRow> = state
        .profiles()
        .filter(|p| Some(&p.user_id) != me && !p.display_name.is_empty())
        .filter(|p| search.trim().is_empty() || matches_search(&p.display_name, search))
        .map(|p| PickRow {
            key: direct_conv_id(&p.user_id).as_str().to_owned(),
            name: p.display_name.clone(),
            avatar: PickAvatar::User(p.user_id.clone()),
            detail: String::new(),
        })
        .collect();
    rows.sort_by_cached_key(|r| (zalor_model::text::sort_key(&r.name), r.key.clone()));
    rows
}

/// The name of the caller behind a conversation id (`u:<uid>`).
fn name(state: &State, conv: &str) -> String {
    let uid = conv.strip_prefix("u:").unwrap_or(conv);
    state
        .profile(&UserId::new(uid))
        .map(|p| p.display_name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| uid.to_owned())
}

pub(crate) fn show(ui: &mut Ui, prefs: &mut AppPrefs, state: &State) {
    let id = Id::unique("zalor-muted-callers");
    let mut adding: Adding = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    crate::components::note::muted(ui, t("callmute.hint"));
    if prefs.muted_callers.is_empty() {
        crate::components::note::muted(ui, t("callmute.none"));
    }
    for conv in prefs.muted_callers.clone().iter() {
        let row = Id::NULL.with(("muted-caller", conv));
        ListRow::new(row, &name(state, conv)).show_with(ui, |ui| {
            if Button::secondary(t("callmute.remove")).show(ui).clicked() {
                Arc::make_mut(&mut prefs.muted_callers).remove(conv);
            }
        });
    }
    let label = if adding.open {
        t("callmute.done")
    } else {
        t("callmute.add")
    };
    if Button::secondary(label).show(ui).clicked() {
        adding = Adding {
            open: !adding.open,
            search: String::new(),
        };
    }
    if adding.open {
        TextField::search("muted-callers-search", &mut adding.search)
            .hint(t("chats.search"))
            .style(FieldStyle::Filled)
            .show(ui);
        let mut picked: Vec<String> = prefs.muted_callers.iter().cloned().collect();
        let rows = rows(state, &adding.search);
        if picker::list(ui, state, &rows, &mut picked, "muted-callers", 240.0)
            && picked.len() <= MAX_MUTED_CALLERS.max(prefs.muted_callers.len())
        {
            prefs.muted_callers = Arc::new(picked.into_iter().collect());
        }
        if prefs.muted_callers.len() >= MAX_MUTED_CALLERS {
            crate::components::note::muted(
                ui,
                tf("callmute.limit", &[("max", &MAX_MUTED_CALLERS.to_string())]),
            );
        }
    }
    ui.data_mut(|d| d.insert_temp(id, adding));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_people_by_their_chat_and_names_the_muted_ones() {
        let mut state = State::default();
        state.apply(zalor_model::ClientEvent::ProfilesLoaded(vec![
            zalor_model::Profile {
                user_id: UserId::new("7"),
                display_name: "Bình".to_owned(),
                avatar_url: None,
            },
        ]));
        let found = rows(&state, "binh");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "u:7");
        assert_eq!(name(&state, "u:7"), "Bình");
        assert_eq!(name(&state, "u:9"), "9");
    }
}
