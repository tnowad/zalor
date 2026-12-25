use chrono::{NaiveDate, NaiveDateTime};

use super::*;
use crate::i18n::{Lang, with_lang};

/// A Friday, at noon.
fn now() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 25)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap()
}

fn says(text: &str) -> Option<String> {
    let p = parse(text, now(), Toward::Future)?;
    let date = p.date.format("%d/%m/%Y");
    Some(match p.time {
        Some(time) => format!("{date} {}", time.format("%H:%M")),
        None => date.to_string(),
    })
}

#[test]
fn the_usual_forms_of_both_languages_are_read() {
    for (typed, meant) in [
        ("25/12/2026 14:30", "25/12/2026 14:30"),
        ("2027-01-02 08:30", "02/01/2027 08:30"),
        ("5/1", "05/01/2027"),
        ("26-12 9h", "26/12/2026 09:00"),
        ("tomorrow 9am", "26/12/2026 09:00"),
        ("Tomorrow at 9:30 pm", "26/12/2026 21:30"),
        ("mai 9h30", "26/12/2026 09:30"),
        ("ngày mai lúc 8 giờ tối", "26/12/2026 20:00"),
        ("sáng mai", "26/12/2026 08:00"),
        ("tối nay", "25/12/2026 20:00"),
        ("Tonight", "25/12/2026 20:00"),
        ("chiều nay 3 giờ rưỡi", "25/12/2026 15:30"),
        ("thứ hai", "28/12/2026"),
        ("Thứ Hai tuần sau 9 giờ", "28/12/2026 09:00"),
        ("thứ 6 tuần sau", "01/01/2027"),
        ("chủ nhật", "27/12/2026"),
        ("t7 14h", "26/12/2026 14:00"),
        ("next monday", "28/12/2026"),
        ("next friday", "01/01/2027"),
        ("friday", "25/12/2026"),
        ("thu 10:00", "31/12/2026 10:00"),
        ("next week", "28/12/2026"),
        ("14:00", "25/12/2026 14:00"),
        ("9:00", "26/12/2026 09:00"),
        ("in 30 minutes", "25/12/2026 12:30"),
        ("2 giờ nữa", "25/12/2026 14:00"),
        ("3 ngày nữa", "28/12/2026"),
    ] {
        assert_eq!(says(typed).as_deref(), Some(meant), "{typed}");
    }
}

#[test]
fn what_is_not_understood_is_not_guessed() {
    for typed in [
        "",
        "soon",
        "31/02/2027",
        "25:00",
        "tomorrow today",
        "13pm",
        "next",
        "monday 5/1",
        "1/1/26",
    ] {
        assert_eq!(says(typed), None, "{typed}");
    }
}

#[test]
fn searches_look_back() {
    let today = now().date();
    let day = |d, m, y| NaiveDate::from_ymd_opt(y, m, d);
    assert_eq!(read_day("26/12", today), day(26, 12, 2025));
    assert_eq!(read_day("hôm qua", today), day(24, 12, 2026));
    assert_eq!(read_day("monday", today), day(21, 12, 2026));
    assert_eq!(read_day("2026-03-01", today), day(1, 3, 2026));
}

#[test]
fn what_the_field_writes_it_reads() {
    for lang in [Lang::En, Lang::Vi] {
        let at = now();
        assert_eq!(
            with_lang(lang, || read(&written(at), now(), at.time())),
            Some(at)
        );
    }
}

#[test]
fn the_field_and_its_calendar_fit_a_finger() {
    for lang in [Lang::En, Lang::Vi] {
        with_lang(lang, || {
            let mut text = "tomorrow 9am".to_owned();
            crate::responsive_tests::fits_a_finger("when-field", |ui| {
                // The calendar held open, as after its button.
                let month = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
                ui.data_mut(|d| d.insert_temp(egui::Id::unique(("when-open", "when")), month));
                let _ = WhenField::time("when", &mut text).show(ui);
            });
        });
    }
}
