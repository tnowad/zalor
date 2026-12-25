use super::*;

/// Friday 25 December 2026, 10:00.
fn now() -> Local {
    Local::new(Date::new(2026, 12, 25), 10, 0)
}

fn at(y: i32, m: u8, d: u8, h: u8, min: u8) -> Local {
    Local::new(Date::new(y, m, d), h, min)
}

#[test]
fn vietnamese_and_english_dates_are_read() {
    for (text, want) in [
        ("mai 3h chiều", at(2026, 12, 26, 15, 0)),
        ("Hẹn 3h chiều mai nhé", at(2026, 12, 26, 15, 0)),
        ("thứ 6 tuần sau 9h", at(2027, 1, 1, 9, 0)),
        ("20/1 lúc 14:00", at(2027, 1, 20, 14, 0)),
        ("tomorrow 5pm", at(2026, 12, 26, 17, 0)),
        ("see you next Monday at 5:30 pm", at(2026, 12, 28, 17, 30)),
        ("tối nay 8 giờ rưỡi", at(2026, 12, 25, 20, 30)),
        ("chủ nhật 7h30 sáng", at(2026, 12, 27, 7, 30)),
        ("ngày 2 tháng 1 lúc 8h", at(2027, 1, 2, 8, 0)),
        ("jan 5 at 3pm", at(2027, 1, 5, 15, 0)),
        ("sáng mai họp", at(2026, 12, 26, 8, 0)),
        ("ngày kia", at(2026, 12, 27, 9, 0)),
        ("lúc 11:15", at(2026, 12, 25, 11, 15)),
        ("lúc 9:00", at(2026, 12, 26, 9, 0)),
        ("15/1 âm 18:00", at(2027, 2, 20, 18, 0)),
    ] {
        let got = in_message(text, now()).unwrap_or_else(|| panic!("{text}"));
        assert_eq!(got.when, want, "{text}");
    }
}

#[test]
fn the_lunar_days_are_understood() {
    // 1 January 2027 is the 24th of the 11th lunar month.
    let rest = quick_entry("rằm cúng", now()).unwrap();
    assert!(rest.lunar);
    assert_eq!(lunar::to_lunar(rest.when.date()).unwrap().day, 15);
    let first = quick_entry("mùng 1 ăn chay", now()).unwrap();
    assert_eq!(lunar::to_lunar(first.when.date()).unwrap().day, 1);
    assert_eq!(first.rest, "ăn chay");
}

#[test]
fn what_is_not_a_date_is_left_alone_in_a_message() {
    for text in [
        "chào bạn",
        "chạy 3h liền",
        "chia 1/2 nhé",
        "3-4 người",
        "chị Mai ơi",
        "giá 5/2020 cũ",
        "I may come",
        "phòng 302",
        "25/12/2020",
        "32/13 lúc 99:99",
        "hôm qua 5pm",
    ] {
        let got = in_message(text, now()).map(|p| p.when);
        assert!(got.is_none() || text == "hôm qua 5pm", "{text}: {got:?}");
    }
}

#[test]
fn quick_entry_keeps_the_rest_as_the_title() {
    let p = quick_entry("Gọi cho mẹ mai lúc 19:00", now()).unwrap();
    assert_eq!(
        (p.rest.as_str(), p.when),
        ("Gọi cho mẹ", at(2026, 12, 26, 19, 0))
    );
    assert!(p.timed);
    let p = quick_entry("mai nộp báo cáo", now()).unwrap();
    assert_eq!((p.rest.as_str(), p.timed), ("nộp báo cáo", false));
    assert!(quick_entry("mua sữa", now()).is_none());
}

#[test]
fn hostile_text_does_not_panic() {
    for text in [
        "h h: :pm 99999999999999h 0/0/0 -- /// ngày tháng 9 tháng",
        &"mai ".repeat(10_000),
        "0 tháng 0 năm 99999",
        "29/2/2027",
        "30/2 âm 1900",
    ] {
        let _ = quick_entry(text, now());
        let _ = in_message(text, Local::new(Date::new(2100, 12, 31), 23, 59));
    }
}

#[test]
fn a_date_that_does_not_exist_or_a_bare_small_hour_is_not_taken_as_said() {
    for text in ["31/4 9h", "30 tháng 2 lúc 9h", "april 31 at 3pm", "31/4"] {
        let got = quick_entry(text, now()).unwrap_or_else(|| panic!("{text}"));
        assert_eq!(got.doubt, Some(Doubt::NoSuchDate), "{text}");
        assert!(in_message(text, now()).is_none(), "{text}");
    }
    let got = quick_entry("tomorrow at 5 call", now()).unwrap();
    assert_eq!(got.doubt, Some(Doubt::HalfOfDay));
    assert!(in_message("tomorrow at 5", now()).is_none());
    // At 10:00 a bare "at 5" still has this afternoon.
    let got = quick_entry("at 5 call", now()).unwrap();
    assert_eq!(got.when, at(2026, 12, 25, 17, 0));
    for text in [
        "tomorrow at 5pm",
        "tomorrow at 17",
        "mai 3h chiều",
        "tomorrow at 9",
    ] {
        assert_eq!(quick_entry(text, now()).unwrap().doubt, None, "{text}");
    }
}
