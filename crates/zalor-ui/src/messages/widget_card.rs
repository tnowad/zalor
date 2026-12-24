//! Widget cards (`chat.webcontent`, "zinstant"): the template the official client downloads
//! from `params.item.data_url`.
//!
//! The download is an **HTML document with inline CSS** (`docs/re/message-actions.md` §9): a
//! `<style>` block of class rules (`._z…_3 { padding: 12px; display: flex; … }`, a
//! `--theme-dark` variant per class) and a `<body>` tree of `div`, `p` and `img` elements that
//! carry those classes. zalor reads the subset that cards use (flex rows and columns, sizes in
//! px or %, padding, margins, colours, font size and weight, corner radius, aspect ratio, an
//! image's `content: url(...)`), lays it out in egui and paints it. Anything else is ignored; a
//! document that does not parse leaves the card's fallback text.
//!
//! Fetching goes through the model like pictures ([`zalor_model::Command::FetchMedia`]); see
//! [`after_frame`].

mod parse;
pub use parse::{Child, Doc, Node, parse};
#[cfg(test)]
use parse::{Dim, color, dim, parse_css, sides};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::text::TextWrapping;
use egui::text::LayoutJob;
use egui::{Color32, CornerRadius, Galley, Painter, Pos2, Rect, TextFormat, Ui, Vec2, vec2};
use zalor_model::{Command, Media, State};

use crate::theme;

// ---- CSS ---------------------------------------------------------------------------------------

/// A colour in each theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Themed {
    pub light: Color32,
    pub dark: Color32,
}

impl Themed {
    fn pick(self, dark: bool) -> Color32 {
        if dark { self.dark } else { self.light }
    }
}

/// One drawn piece, in card coordinates.
#[derive(Clone)]
pub enum Item {
    Fill {
        rect: Rect,
        color: Themed,
        radius: f32,
    },
    Image {
        rect: Rect,
        url: String,
        radius: f32,
    },
    Text {
        pos: Pos2,
        galley: Arc<Galley>,
        color: Themed,
    },
}

zalo_redact::redacted_debug!(
    enum Item {
        Fill,
        Image,
        Text,
    }
);

/// A laid out widget card.
#[derive(Clone, Debug)]
pub struct Laid {
    pub size: Vec2,
    pub items: Vec<Item>,
}

const DEFAULT_TEXT: Themed = Themed {
    light: Color32::from_rgb(0x08, 0x1b, 0x3a),
    dark: Color32::from_rgb(0xdf, 0xe2, 0xe7),
};
/// A card is never wider than the official one's 360 px unless the CSS says otherwise.
pub const MAX_WIDTH: f32 = 360.0;
/// Pictures with no size of their own: 16:9.
const DEFAULT_ASPECT: f32 = 16.0 / 9.0;

struct Ctx<'a> {
    painter: &'a Painter,
    items: Vec<Item>,
}

#[derive(Clone, Copy)]
struct Inherited {
    color: Themed,
    size: f32,
    bold: bool,
}

fn themed(light: Option<Color32>, dark: Option<Color32>, base: Themed) -> Themed {
    Themed {
        light: light.unwrap_or(base.light),
        dark: dark.or(light).unwrap_or(base.dark),
    }
}

/// Lays `doc` out for a card up to `width` wide.
pub fn layout(painter: &Painter, doc: &Doc, width: f32) -> Laid {
    let mut cx = Ctx {
        painter,
        items: Vec::new(),
    };
    let inherit = Inherited {
        color: DEFAULT_TEXT,
        size: 14.0,
        bold: false,
    };
    let avail = width.min(MAX_WIDTH);
    let size = place_children(&mut cx, &doc.root, Pos2::ZERO, avail, inherit, false);
    Laid {
        size: vec2(size.x.max(1.0), size.y.max(1.0)),
        items: cx.items,
    }
}

/// Lays out the children of `node` (a column, unless `row`) in a box `width` wide at `origin`;
/// returns the size used.
#[expect(clippy::cast_precision_loss, reason = "a few children")]
fn place_children(
    cx: &mut Ctx<'_>,
    node: &Node,
    origin: Pos2,
    width: f32,
    inh: Inherited,
    row: bool,
) -> Vec2 {
    let kids: Vec<&Child> = node
        .children
        .iter()
        .filter(|c| match c {
            Child::Node(n) => !n.light.hidden && !n.light.absolute,
            Child::Text(_) => true,
        })
        .collect();
    if kids.is_empty() {
        return Vec2::ZERO;
    }
    if !row {
        let mut y = origin.y;
        let mut used = 0.0_f32;
        for kid in kids {
            let s = place_child(cx, kid, Pos2::new(origin.x, y), width, inh);
            y += s.y;
            used = used.max(s.x);
        }
        return vec2(used, y - origin.y);
    }
    // A row: children with a width take it; the others share what is left.
    let widths: Vec<Option<f32>> = kids
        .iter()
        .map(|k| match k {
            Child::Node(n) => n
                .light
                .width
                .resolve(width)
                .map(|w| w + n.light.margin[1] + n.light.margin[3]),
            Child::Text(_) => None,
        })
        .collect();
    let fixed: f32 = widths.iter().flatten().sum();
    let flexible = widths.iter().filter(|w| w.is_none()).count().max(1);
    let share = ((width - fixed) / flexible as f32).max(0.0);
    let mut x = origin.x;
    let mut tallest = 0.0_f32;
    for (kid, w) in kids.into_iter().zip(widths) {
        let w = w.unwrap_or(share);
        let s = place_child(cx, kid, Pos2::new(x, origin.y), w, inh);
        x += w;
        tallest = tallest.max(s.y);
    }
    vec2(x - origin.x, tallest)
}

/// Lays out one child in a slot `width` wide at `at`; returns the size it takes, margins in.
fn place_child(cx: &mut Ctx<'_>, kid: &Child, at: Pos2, width: f32, inh: Inherited) -> Vec2 {
    match kid {
        Child::Text(t) => place_text(cx, t, at, width, inh),
        Child::Node(n) => place_node(cx, n, at, width, inh),
    }
}

fn place_text(cx: &mut Ctx<'_>, text: &str, at: Pos2, width: f32, inh: Inherited) -> Vec2 {
    let mut job = LayoutJob::default();
    let font = if inh.bold {
        theme::semibold(inh.size)
    } else {
        theme::regular(inh.size)
    };
    crate::emoji_art::append(
        &mut job,
        text,
        0.0,
        &TextFormat::simple(font, Color32::PLACEHOLDER),
    );
    job.wrap = TextWrapping::wrap_at_width(width.max(20.0));
    let galley = cx.painter.layout_job(job);
    let size = galley.size();
    cx.items.push(Item::Text {
        pos: at,
        galley,
        color: inh.color,
    });
    size
}

#[expect(clippy::many_single_char_names, reason = "CSS box geometry")]
fn place_node(cx: &mut Ctx<'_>, n: &Node, at: Pos2, slot: f32, inh: Inherited) -> Vec2 {
    let (s, d) = (&n.light, &n.dark);
    let [mt, mr, mb, ml] = s.margin;
    let outer_w = slot - ml - mr;
    let mut w = s.width.resolve(outer_w).unwrap_or(outer_w);
    if let Some(max) = s.max_width.resolve(outer_w) {
        w = w.min(max);
    }
    let w = w.max(1.0);
    let origin = Pos2::new(at.x + ml, at.y + mt);
    let inner = Inherited {
        color: themed(s.color, d.color, inh.color),
        size: s.font_size.unwrap_or(inh.size),
        bold: s.bold.unwrap_or(inh.bold),
    };
    // A picture: its width, and a height from the CSS height, the aspect ratio or 16:9.
    if let Some(url) = s.image.as_ref().filter(|_| n.tag == "img") {
        let h = s
            .height
            .resolve(w)
            .or_else(|| s.aspect.map(|a| w / a))
            .unwrap_or(w / DEFAULT_ASPECT);
        cx.items.push(Item::Image {
            rect: Rect::from_min_size(origin, vec2(w, h)),
            url: url.clone(),
            radius: s.radius,
        });
        return vec2(w + ml + mr, h + mt + mb);
    }
    let [pt, pr, pb, pl] = s.padding;
    // The background goes under the children: reserve its slot, fill in the height after.
    let fill_at = cx.items.len();
    if s.background.is_some() || d.background.is_some() {
        cx.items.push(Item::Fill {
            rect: Rect::NOTHING,
            color: themed(
                s.background,
                d.background,
                Themed {
                    light: Color32::TRANSPARENT,
                    dark: Color32::TRANSPARENT,
                },
            ),
            radius: s.radius,
        });
    }
    let content = place_children(
        cx,
        n,
        Pos2::new(origin.x + pl, origin.y + pt),
        (w - pl - pr).max(1.0),
        inner,
        s.row,
    );
    let mut h = content.y + pt + pb;
    if let Some(fixed) = s.height.resolve(w) {
        h = fixed;
    } else if let Some(a) = s.aspect {
        h = h.max(w / a);
    }
    if let Some(Item::Fill { rect, .. }) = cx.items.get_mut(fill_at)
        && *rect == Rect::NOTHING
    {
        *rect = Rect::from_min_size(origin, vec2(w, h));
    }
    vec2(w + ml + mr, h + mt + mb)
}

// ---- painting ----------------------------------------------------------------------------------

/// Paints `laid` with its top-left at `origin`.
pub fn paint(ui: &Ui, state: &State, laid: &Laid, origin: Pos2) {
    let dark = ui.visuals().dark_mode;
    let off = origin.to_vec2();
    let painter = ui.painter();
    for item in &laid.items {
        match item {
            Item::Fill {
                rect,
                color,
                radius,
            } => {
                painter.rect_filled(
                    rect.translate(off),
                    CornerRadius::from(*radius),
                    color.pick(dark),
                );
            }
            Item::Image { rect, url, radius } => {
                let r = rect.translate(off);
                match crate::media::texture(ui, state, url) {
                    Some(texture) => crate::message_parts::paint_cover(ui, &texture, r, *radius),
                    None => crate::message_parts::placeholder(ui, r, crate::icons::IMAGE, 8),
                }
            }
            Item::Text { pos, galley, color } => {
                let at = *pos + off;
                let c = color.pick(dark);
                painter.galley(at, galley.clone(), c);
                crate::emoji_art::paint(painter, galley, at, c);
            }
        }
    }
}

// ---- fetching ----------------------------------------------------------------------------------

/// What is known of one widget document.
#[derive(Clone)]
enum Entry {
    Fetching,
    Ready(Arc<Doc>),
    /// The download or the parse failed: the card keeps its fallback text.
    Failed,
}

#[derive(Default)]
struct Registry {
    entries: HashMap<String, Entry>,
    wanted: Vec<String>,
    /// Bumps when a document arrives, so rows laid out with the fallback are measured again.
    revision: u64,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

/// The parsed document of `url`, once it has arrived; asks for it the first time.
pub fn lookup(url: &str) -> Option<Arc<Doc>> {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        match r.entries.get(url) {
            Some(Entry::Ready(doc)) => Some(doc.clone()),
            Some(Entry::Fetching | Entry::Failed) => None,
            None => {
                r.entries.insert(url.to_owned(), Entry::Fetching);
                r.wanted.push(url.to_owned());
                None
            }
        }
    })
}

/// A number that changes whenever a widget document arrives.
pub fn revision() -> u64 {
    REGISTRY.with(|r| r.borrow().revision)
}

/// Turns the wanted documents into fetches, and arrived ones into parsed documents. Returns
/// the fetch commands.
pub fn after_frame(state: &mut State) -> Vec<Command> {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        let wanted: Vec<String> = std::mem::take(&mut r.wanted);
        let mut commands: Vec<Command> = wanted
            .iter()
            .filter_map(|url| state.request_media(url))
            .collect();
        let fetching: Vec<String> = r
            .entries
            .iter()
            .filter(|(_, e)| matches!(e, Entry::Fetching))
            .map(|(u, _)| u.clone())
            .collect();
        for url in fetching {
            match state.media(&url) {
                Some(Media::Loaded(bytes)) => {
                    let parsed = std::str::from_utf8(bytes).ok().and_then(parse);
                    let entry = parsed.map_or(Entry::Failed, |d| Entry::Ready(Arc::new(d)));
                    if matches!(entry, Entry::Ready(_)) {
                        r.revision += 1;
                    }
                    r.entries.insert(url.clone(), entry);
                    state.take_media(&url);
                }
                Some(Media::Failed) => {
                    r.entries.insert(url, Entry::Failed);
                }
                None => commands.extend(state.request_media(&url)),
                Some(Media::Pending) => {}
            }
        }
        commands
    })
}

/// Puts a parsed document in the registry (tests).
#[cfg(test)]
pub fn insert_for_test(url: &str, doc: Doc) {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        r.entries
            .insert(url.to_owned(), Entry::Ready(Arc::new(doc)));
        r.revision += 1;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real card (an Official Account post), with invented content.
    const SAMPLE: &str = r#"
<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <style>.aaaa--theme-dark {  }
._z_0 { flex-direction: column; flex-shrink: 0; display: flex; position: relative; }
._z_1 { background-color: white; flex-direction: column; display: flex; position: relative; max-width: 360px; }
._z_1--theme-dark { background-color: #282d33; }
._z_4 { width: 100%; height: auto; border-top-left-radius: 10px; border-top-right-radius: 10px; aspect-ratio: 16/9; content: url(https://img.test/a.jpg); }
._z_5 { padding: 12px; flex-direction: column; display: flex; }
._z_6 { position: absolute; top: 0px; left: 0px; right: 0px; bottom: 0px; display: flex; }
._z_7 { font-size: 15; color: #222; margin-bottom: 6px; font-weight: medium; }
._z_7--theme-dark { color: #fff; }
._z_8 { color: #222; font-size: 14; }
</style>
<zinstant-attr-theme>[{"_z_0":{"data-insight-category":"X"}}]</zinstant-attr-theme>
<meta name="template" content="{&quot;revision&quot;:2}"/>
</head>
<body>
    <div id="container" class="_z_0">
        <div class="flex-column bg-primary _z_1" style="border-radius: 10px;" id="MessageContainer">
            <div id="PostContainer" class="effect-none _z_0">
                <img class="rounded-t-10 _z_4">
                <div class="p-12 _z_5">
                    <p class="text-primary _z_7">
                        TH&Ocirc;NG B&Aacute;O &amp; l&#7883;ch
                    </p>
                    <p class="text-md _z_8">
                        Hello   world
                    </p>
                </div>
                <div class="absolute _z_6" id="post-item"></div>
            </div>
        </div>
    </div>
</body>
</html>"#;

    fn find<'a>(n: &'a Node, tag: &str, out: &mut Vec<&'a Node>) {
        if n.tag == tag {
            out.push(n);
        }
        for c in &n.children {
            if let Child::Node(k) = c {
                find(k, tag, out);
            }
        }
    }

    #[test]
    #[allow(clippy::float_cmp, reason = "exact values read from the CSS")]
    fn parses_the_style_block_and_the_body_tree() {
        let doc = parse(SAMPLE).unwrap();
        let mut ps = Vec::new();
        find(&doc.root, "p", &mut ps);
        assert_eq!(ps.len(), 2);
        // Entities and whitespace.
        assert!(matches!(&ps[1].children[0], Child::Text(t) if t == "Hello world"));
        // `&Ocirc;` is not decoded (unknown entity stays as text), numeric ones are.
        assert!(matches!(&ps[0].children[0], Child::Text(t) if t.contains("& l\u{1ecb}ch")));
        assert_eq!(ps[0].light.font_size, Some(15.0));
        assert_eq!(ps[0].light.bold, Some(true));
        assert_eq!(ps[0].light.color, color("#222"));
        assert_eq!(ps[0].dark.color, Some(Color32::WHITE));
        assert_eq!(ps[0].light.margin[2], 6.0);
        // The picture: its image comes from `content: url(...)`, not an `src`.
        let mut imgs = Vec::new();
        find(&doc.root, "img", &mut imgs);
        assert_eq!(
            imgs[0].light.image.as_deref(),
            Some("https://img.test/a.jpg")
        );
        assert_eq!(imgs[0].light.width, Dim::Pct(100.0));
        assert!((imgs[0].light.aspect.unwrap() - 16.0 / 9.0).abs() < 1e-4);
        assert_eq!(imgs[0].light.radius, 10.0);
        // The card: inline style, dark background, max width.
        let mut divs = Vec::new();
        find(&doc.root, "div", &mut divs);
        let card = divs
            .iter()
            .find(|d| d.light.max_width == Dim::Px(360.0))
            .unwrap();
        assert_eq!(card.light.background, Some(Color32::WHITE));
        assert_eq!(card.dark.background, color("#282d33"));
        assert_eq!(card.light.radius, 10.0);
        // The overlay is absolute.
        assert!(divs.iter().any(|d| d.light.absolute));
        // Head content (style, attr JSON, meta) is not text.
        assert!(!format!("{doc:?}").contains("data-insight"));
    }

    #[test]
    fn unusable_documents_do_not_parse() {
        assert!(parse("").is_none());
        assert!(parse("<html><body><div></div></body></html>").is_none());
        assert!(parse("<body><div class=\"x\"><p> </p></div></body>").is_none());
        assert!(
            parse("<body><p>hi</p>").is_some(),
            "an unclosed tag is closed at the end"
        );
    }

    #[test]
    #[allow(clippy::float_cmp, reason = "exact values read from the CSS")]
    fn colours_and_lengths() {
        assert_eq!(color("#fff"), Some(Color32::WHITE));
        assert_eq!(color("#1f344d"), Some(Color32::from_rgb(0x1f, 0x34, 0x4d)));
        assert_eq!(
            color("rgba(0, 0, 0, 0.5)"),
            Some(Color32::from_rgba_unmultiplied(0, 0, 0, 128))
        );
        assert_eq!(color("white"), Some(Color32::WHITE));
        assert_eq!(color("nonsense"), None);
        assert_eq!(dim("12px"), Dim::Px(12.0));
        assert_eq!(dim("50%"), Dim::Pct(50.0));
        assert_eq!(dim("auto"), Dim::Auto);
        assert_eq!(sides("1px 2px"), [1.0, 2.0, 1.0, 2.0]);
        assert_eq!(sides("1 2 3"), [1.0, 2.0, 3.0, 2.0]);
        let css = parse_css(".a, .b { x: 1; width: 3px } /* c */ .a { color: red }");
        assert_eq!(css["a"].len(), 3);
        assert_eq!(css["b"].len(), 2);
    }

    fn laid(width: f32) -> Laid {
        let doc = parse(SAMPLE).unwrap();
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::definitions());
        let mut out = None;
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            out = Some(layout(ui.painter(), &doc, width));
        });
        frame.textures_delta.clear();
        out.unwrap()
    }

    #[test]
    fn the_card_is_laid_out_picture_over_text_within_its_max_width() {
        let l = laid(500.0);
        assert!((l.size.x - 360.0).abs() < 0.5, "{:?}", l.size);
        let image = l
            .items
            .iter()
            .find_map(|i| match i {
                Item::Image { rect, url, .. } => Some((*rect, url.clone())),
                _ => None,
            })
            .unwrap();
        assert_eq!(image.1, "https://img.test/a.jpg");
        assert!((image.0.width() - 360.0).abs() < 0.5);
        assert!((image.0.height() - 202.5).abs() < 0.5, "16:9 of 360");
        let texts: Vec<Pos2> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2);
        // Below the picture, inside the 12 px padding, and the second under the first.
        assert!(texts[0].y >= image.0.max.y + 12.0 - 0.5);
        assert!((texts[0].x - 12.0).abs() < 0.5);
        assert!(texts[1].y > texts[0].y);
        assert!(l.size.y > image.0.max.y + 24.0);
        // The card's white background (dark: #282d33) is drawn first.
        let Item::Fill { color, rect, .. } = &l.items[0] else {
            panic!("the card has a fill first");
        };
        assert_eq!(color.light, Color32::WHITE);
        assert!((rect.height() - l.size.y).abs() < 0.5);
        // A narrow window narrows the card.
        assert!((laid(300.0).size.x - 300.0).abs() < 0.5);
    }

    #[test]
    fn registry_asks_once_parses_on_arrival_and_keeps_the_fallback_on_failure() {
        use zalor_model::{Account, ClientEvent, UserId};
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let before = revision();
        assert!(lookup("https://w.test/ok").is_none());
        assert!(lookup("https://w.test/ok").is_none(), "asked once");
        assert!(lookup("https://w.test/bad").is_none());
        let cmds = after_frame(&mut s);
        assert_eq!(cmds.len(), 2);
        s.apply(ClientEvent::MediaLoaded {
            url: "https://w.test/ok".into(),
            bytes: SAMPLE.as_bytes().to_vec(),
        });
        s.apply(ClientEvent::MediaLoaded {
            url: "https://w.test/bad".into(),
            bytes: b"<html></html>".to_vec(),
        });
        assert!(after_frame(&mut s).is_empty());
        assert!(lookup("https://w.test/ok").is_some());
        assert!(
            lookup("https://w.test/bad").is_none(),
            "a failed card stays on its fallback"
        );
        assert!(revision() > before);
    }
}
