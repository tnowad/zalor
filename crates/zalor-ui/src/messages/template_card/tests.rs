#![allow(clippy::float_cmp, clippy::needless_pass_by_value)] // exact layout sizes; short helpers

use super::*;
use zalor_model::{TemplateButton, TemplateItem};

fn item(title: &str, thumb: Option<&str>, url: Option<&str>) -> TemplateItem {
    TemplateItem {
        action: None,
        title: title.into(),
        description: String::new(),
        thumb_url: thumb.map(Into::into),
        url: url.map(Into::into),
    }
}

fn oa() -> Template {
    Template {
        quick_replies: Vec::new(),
        kind: TemplateKind::OaList,
        header: Some(TemplateItem {
            description: "Có thiết bị mới đăng nhập 😀".into(),
            ..item("Thông báo", Some("https://p.test/b.jpg"), None)
        }),
        rows: vec![
            item(
                "Xem chi tiết",
                Some("https://p.test/r.png"),
                Some("https://zalo.test/r"),
            ),
            item("Không phải tôi", None, None),
        ],
        buttons: Vec::new(),
        avatar_url: None,
        preview: "Thông báo".into(),
        data_url: None,
    }
}

fn with_painter<R>(f: impl FnOnce(&Ui, &Painter) -> R) -> R {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut result = None;
    let mut f = Some(f);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(f) = f.take() {
            result = Some(f(ui, ui.painter()));
        }
    });
    out.textures_delta.clear();
    result.unwrap()
}

#[test]
fn oa_list_has_banner_text_rows_and_row_links() {
    let l = with_painter(|ui, painter| layout(painter, theme::palette(ui), &oa(), 300.0));
    assert_eq!(l.size.x, 300.0);
    let pictures = l
        .parts
        .iter()
        .filter(|p| matches!(p, Part::Picture { .. }))
        .count();
    assert_eq!(pictures, 2, "banner and one row thumbnail");
    assert_eq!(
        l.parts
            .iter()
            .filter(|p| matches!(p, Part::Divider { .. }))
            .count(),
        2
    );
    // The banner keeps the official 360 x 232 ratio.
    let Part::Picture { rect, .. } = &l.parts[0] else {
        panic!("banner first")
    };
    assert!((rect.height() - (300.0 * BANNER_MAX / MAX_WIDTH).round()).abs() < 0.5);
    // Only the row with a web link is clickable.
    assert_eq!(l.links.len(), 1);
    assert_eq!(l.links[0].1, Target::Url("https://zalo.test/r".into()));
    assert!(l.links[0].0.min.y > rect.max.y);
    assert!(l.size.y > rect.height() + ROW_THUMB);
}

#[test]
fn ecard_widget_and_generic_layouts() {
    let ecard = Template {
        kind: TemplateKind::Ecard,
        header: Some(item("Sinh nhật", Some("https://p.test/bg.jpg"), None)),
        avatar_url: Some("https://p.test/a.jpg".into()),
        buttons: vec![
            TemplateButton {
                action: None,
                label: "Gửi lời chúc".into(),
                url: Some("https://zalo.test/w".into()),
            },
            TemplateButton {
                action: None,
                label: "Phone only".into(),
                url: None,
            },
        ],
        ..Template::default()
    };
    let widget = Template {
        kind: TemplateKind::Widget,
        header: Some(TemplateItem {
            description: "Lan invited you".into(),
            ..TemplateItem::default()
        }),
        buttons: vec![TemplateButton {
            action: None,
            label: "View".into(),
            url: Some("https://zalo.test/g".into()),
        }],
        ..Template::default()
    };
    let generic = Template {
        kind: TemplateKind::Generic,
        header: Some(item("Promo", None, Some("https://shop.test/x"))),
        ..Template::default()
    };
    let (e, w, g) = with_painter(|ui, painter| {
        let p = theme::palette(ui);
        (
            layout(painter, p, &ecard, 300.0),
            layout(painter, p, &widget, 300.0),
            layout(painter, p, &generic, 300.0),
        )
    });
    assert!(e.parts.iter().any(|p| matches!(p, Part::Avatar { .. })));
    assert_eq!(
        e.parts
            .iter()
            .filter(|p| matches!(p, Part::Button { .. }))
            .count(),
        2
    );
    assert_eq!(e.links.len(), 1, "phone-only buttons do not open anything");
    assert_eq!(
        w.links,
        vec![(w.links[0].0, Target::Url("https://zalo.test/g".into()))]
    );
    // The generic card shows the link's host and opens the link.
    assert_eq!(g.links.len(), 1);
    assert_eq!(
        g.parts
            .iter()
            .filter(|p| matches!(p, Part::Text { .. }))
            .count(),
        2
    );
}

#[test]
fn empty_template_still_has_a_size_and_paints() {
    let empty = Template::default();
    with_painter(|ui, painter| {
        let l = layout(painter, theme::palette(ui), &empty, 200.0);
        assert!(l.size.y >= 1.0);
        let state = State::new();
        let rect = Rect::from_min_size(Pos2::ZERO, l.size);
        let response = ui.interact(rect, egui::Id::unique("t"), egui::Sense::click());
        paint(ui, &state, &l, rect, &response);
        let full = layout(painter, theme::palette(ui), &oa(), 300.0);
        paint(
            ui,
            &state,
            &full,
            Rect::from_min_size(Pos2::ZERO, full.size),
            &response,
        );
    });
}

#[test]
fn widths_are_clamped() {
    assert_eq!(width(1000.0), MAX_WIDTH);
    assert_eq!(width(100.0), 180.0);
    assert_eq!(host("https://www.zalo.me/a?b"), "zalo.me");
}

#[test]
fn a_widget_with_a_downloaded_layout_is_drawn_from_it_and_keeps_its_fallback_otherwise() {
    let widget = Template {
        kind: TemplateKind::Widget,
        header: Some(TemplateItem {
            description: "Fallback line".into(),
            ..TemplateItem::default()
        }),
        data_url: Some("https://w.zadn.vn/layout".into()),
        ..Template::default()
    };
    // Not downloaded yet: the fallback text.
    let before = with_painter(|ui, painter| layout(painter, theme::palette(ui), &widget, 300.0));
    assert!(before.widget.is_none());
    assert!(before.parts.iter().any(|p| matches!(p, Part::Text { .. })));
    // Downloaded: the document's layout, which is taller than one text line.
    let doc = crate::widget_card::parse(
        "<style>.c{flex-direction: column; padding: 10px; background-color: white;} \
         .t{font-size: 15; color: #222}</style>\
         <body><div class=\"c\"><p class=\"t\">Hello card</p><img style=\"content: url(https://p.test/x.jpg); width: 100%; aspect-ratio: 2/1\"></div></body>",
    )
    .unwrap();
    crate::widget_card::insert_for_test("https://w.zadn.vn/layout", doc);
    let after = with_painter(|ui, painter| layout(painter, theme::palette(ui), &widget, 300.0));
    let laid = after.widget.as_ref().expect("the downloaded layout");
    assert!(
        after.parts.is_empty(),
        "the fallback text is not drawn as well"
    );
    assert!(laid.size.y > 100.0, "{:?}", laid.size);
    assert!(after.size.y >= laid.size.y);
    assert!(after.size.y > before.size.y);
}
