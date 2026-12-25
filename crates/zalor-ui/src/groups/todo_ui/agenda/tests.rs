use chrono::NaiveDate;
use zalor_model::planner::{Every, Own};
use zalor_model::{ConvId, Timestamp};

use super::*;
use crate::responsive_tests::fits_a_finger;
use crate::todo_ui::TodoUi;

fn filled() -> crate::model::SharedModel {
    let model = crate::snooze::tests::signed_in();
    let mut core = model.lock();
    let now = time_fmt::now();
    let conv = ConvId::new("u:an");
    for (title, after, every) in [
        ("Gọi cho mẹ", HOUR, Every::Once),
        (
            "Giỗ ông nội, mang hoa và trái cây về quê sớm",
            2 * HOUR,
            Every::LunarYearly,
        ),
    ] {
        let own = Own {
            title: title.into(),
            at: now.millis() + after,
            every,
            conv: Some(conv.clone()),
            ..Own::default()
        };
        core.state_mut().add_reminder(own, now).unwrap();
    }
    core.state_mut()
        .snooze_chat(&conv, Timestamp(now.millis() + HOUR));
    drop(core);
    model
}

fn agenda_board() -> TodoUi {
    let mut todo = TodoUi::default();
    todo.show_agenda();
    todo
}

#[test]
fn the_agenda_and_its_month_fit_a_finger_with_a_row_open() {
    let model = filled();
    for span in [Span::Today, Span::Month] {
        let mut todo = agenda_board();
        todo.agenda.span = span;
        todo.agenda.quick = "mai 3h chiều gọi mẹ".into();
        let what = {
            let core = model.lock();
            let now = time_fmt::now().millis();
            let item = core
                .state()
                .agenda(now, now + 3 * HOUR, now, &time_fmt::offset_at)
                .remove(0);
            (item.what, item.at)
        };
        todo.agenda.selected = Some(what);
        fits_a_finger("agenda", |ui| {
            todo.pane(ui, &mut model.lock());
        });
    }
}

#[test]
fn the_new_reminder_dialog_fits_a_finger() {
    let model = filled();
    let mut todo = agenda_board();
    todo.agenda.new_reminder();
    fits_a_finger("new reminder", |ui| {
        todo.dialogs(ui.ctx(), &mut model.lock());
    });
}

#[test]
fn a_lunar_day_is_written_beside_the_date() {
    let tet = NaiveDate::from_ymd_opt(2027, 2, 6).unwrap();
    let (words, holiday) = lunar_words(tet).unwrap();
    assert_eq!(words, tf("lunar.date", &[("d", "1"), ("m", "1")]));
    assert_eq!(holiday, Some(t("lunar.tet")));
    assert_eq!(lunar_short(tet), Some(("1/1".to_owned(), true)));
}

#[test]
fn a_chat_hidden_after_it_was_picked_leaves_the_filter() {
    let model = filled();
    let conv = ConvId::new("u:an");
    let mut todo = agenda_board();
    todo.agenda.chat = Some(conv.clone());
    let ctx = egui::Context::default();
    let _ = model.lock().state_mut().hide_conversation(&conv, true);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        todo.pane(ui, &mut model.lock());
    });
    out.textures_delta.clear();
    assert_eq!(todo.agenda.chat, None);
}
