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
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use zalo_redact::catching;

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
    light: crate::theme::LIGHT.text,
    dark: crate::theme::DARK.text,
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
    let mut size = place_children(&mut cx, &doc.root, Pos2::ZERO, avail, inherit, false);
    if doc.shortened {
        let note = crate::i18n::t("widget.shortened");
        let below = Pos2::new(8.0, size.y + 4.0);
        let used = place_text(&mut cx, note, below, (avail - 16.0).max(20.0), inherit);
        size = vec2(size.x.max(used.x + 16.0).min(avail), size.y + used.y + 8.0);
    }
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
                if !may_load(url) {
                    held_picture(ui, url, r);
                    continue;
                }
                if matches!(state.media(url), Some(Media::Failed)) {
                    held_picture(ui, url, r);
                    continue;
                }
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

/// The place of a picture that waits for a press (it is from outside Zalo, or its download
/// failed): the host's name and words about it.
fn held_picture(ui: &Ui, url: &str, rect: Rect) {
    crate::message_parts::placeholder(ui, rect, crate::icons::IMAGE, 8);
    let id = ui
        .scope_id()
        .with(("widget-held", url, rect.min.y.to_bits()));
    let response = ui.interact(rect, id, egui::Sense::click());
    let (words, host) = button_words(url, "widget.picture_from");
    let color = ui.visuals().text_color();
    let font = theme::regular(crate::tokens::text::CAPTION);
    let line = ui.fonts_mut(|f| f.row_height(&font));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rows = (rect.height() / line).max(1.0) as usize;
    let width = (rect.width() - 8.0).max(20.0);
    let galley = crate::media::host_label(ui.painter(), words, &host, &font, color, width, rows);
    crate::components::named(&response, || crate::i18n::tf(words, &[("host", &host)]));
    let at = rect.center() - galley.size() / 2.0;
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .galley(at, galley, color);
    if crate::front::one_press(&response) {
        allow(url);
        crate::media::allow(ui.ctx(), url);
        ui.ctx().request_repaint();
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
    /// The download did not arrive (the network, an expired file, a redirect out of Zalo):
    /// the user may try again.
    Unreached,
}

#[derive(Default)]
struct Registry {
    entries: HashMap<String, Entry>,
    wanted: Vec<String>,
    /// Addresses outside Zalo the user pressed to load.
    allowed: HashSet<String>,
    /// Downloads to try again.
    retry: Vec<String>,
    /// [`State::moved`] as of the last frame: Zalo addresses that lead elsewhere.
    moved: HashMap<String, String>,
    /// Bumps when a document arrives, so rows laid out with the fallback are measured again.
    revision: u64,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

/// Whether what is at `url` may be fetched without the user asking: a message names the
/// address, and fetching it tells that site who reads it, and when.
pub fn may_load(url: &str) -> bool {
    zalor_model::links::is_zalo_address(url) || REGISTRY.with(|r| r.borrow().allowed.contains(url))
}

/// Whether the card shows a button that loads `url`.
pub fn waits_for_user(url: &str) -> bool {
    !may_load(url) || failed(url)
}

/// Whether the last download of `url` did not arrive.
pub fn failed(url: &str) -> bool {
    REGISTRY.with(|r| matches!(r.borrow().entries.get(url), Some(Entry::Unreached)))
}

/// The user pressed to load `url`, or to try it again. An address of Zalo's own stays as
/// restricted as before; only another site's is let in.
pub fn allow(url: &str) {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        if matches!(r.entries.get(url), Some(Entry::Unreached)) {
            r.entries.remove(url);
        }
        r.retry.push(url.to_owned());
        if !zalor_model::links::is_zalo_address(url) {
            r.allowed.insert(url.to_owned());
        }
        r.revision += 1;
    });
}

/// The words and the host on the button that loads `url`; `from` are those for an address
/// that was never tried.
pub fn button_words(url: &str, from: &'static str) -> (&'static str, String) {
    let moved = REGISTRY.with(|r| r.borrow().moved.get(url).cloned());
    let words = if failed(url) && moved.is_none() {
        "widget.load_failed"
    } else {
        from
    };
    (words, crate::media::shown_host(moved.as_deref(), url))
}

/// The parsed document of `url`, once it has arrived; asks for it the first time. `None` for
/// an address that waits for the user ([`may_load`]).
pub fn lookup(url: &str) -> Option<Arc<Doc>> {
    if !may_load(url) {
        return None;
    }
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        match r.entries.get(url) {
            Some(Entry::Ready(doc)) => Some(doc.clone()),
            Some(Entry::Fetching | Entry::Failed | Entry::Unreached) => None,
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
        let mut commands = Vec::new();
        for url in std::mem::take(&mut r.retry) {
            commands.extend(state.follow_redirect(&url));
            state.retry_media(&url);
        }
        if r.moved != *state.moved() {
            r.moved.clone_from(state.moved());
            r.revision += 1;
        }
        let wanted: Vec<String> = std::mem::take(&mut r.wanted);
        commands.extend(wanted.iter().filter_map(|url| state.request_media(url)));
        let fetching: Vec<String> = r
            .entries
            .iter()
            .filter(|(_, e)| matches!(e, Entry::Fetching))
            .map(|(u, _)| u.clone())
            .collect();
        for url in fetching {
            match state.media(&url) {
                Some(Media::Loaded(bytes)) => {
                    // It comes from whoever sent the message: should the parser ever panic,
                    // the card keeps its fallback text.
                    let parsed = std::str::from_utf8(bytes)
                        .ok()
                        .and_then(|html| catching(|| parse(html)).ok().flatten());
                    let entry = parsed.map_or(Entry::Failed, |d| Entry::Ready(Arc::new(d)));
                    if matches!(entry, Entry::Ready(_)) {
                        r.revision += 1;
                    }
                    r.entries.insert(url.clone(), entry);
                    state.take_media(&url);
                }
                Some(Media::Failed) => {
                    r.revision += 1;
                    r.entries.insert(url, Entry::Unreached);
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
        assert!(lookup("https://w.zadn.vn/ok").is_none());
        assert!(lookup("https://w.zadn.vn/ok").is_none(), "asked once");
        assert!(lookup("https://w.zadn.vn/bad").is_none());
        let cmds = after_frame(&mut s);
        assert_eq!(cmds.len(), 2);
        s.apply(ClientEvent::MediaLoaded {
            url: "https://w.zadn.vn/ok".into(),
            bytes: SAMPLE.as_bytes().to_vec(),
        });
        s.apply(ClientEvent::MediaLoaded {
            url: "https://w.zadn.vn/bad".into(),
            bytes: b"<html></html>".to_vec(),
        });
        assert!(after_frame(&mut s).is_empty());
        assert!(lookup("https://w.zadn.vn/ok").is_some());
        assert!(
            lookup("https://w.zadn.vn/bad").is_none(),
            "a failed card stays on its fallback"
        );
        assert!(revision() > before);
    }

    /// A failed download offers another try, which does not count as letting the site in.
    #[test]
    fn a_failed_download_can_be_tried_again() {
        use zalor_model::{Account, ClientEvent, UserId};
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let url = "https://w.zadn.vn/moved";
        let fetch = [Command::FetchMedia { url: url.into() }];
        assert!(lookup(url).is_none());
        assert_eq!(after_frame(&mut s), fetch);
        assert!(!waits_for_user(url));
        s.apply(ClientEvent::MediaFailed {
            url: url.into(),
            reason: "refused".into(),
        });
        after_frame(&mut s);
        assert!(waits_for_user(url) && failed(url));
        allow(url);
        assert!(!waits_for_user(url));
        assert!(REGISTRY.with(|r| !r.borrow().allowed.contains(url)));
        assert!(
            after_frame(&mut s).is_empty(),
            "the failure is forgotten first"
        );
        assert!(lookup(url).is_none());
        assert_eq!(after_frame(&mut s), fetch);
    }
}

#[cfg(test)]
mod hostile_tests {
    use super::*;

    fn urls(n: &Node, found: &mut Vec<String>) {
        found.extend(n.light.image.clone());
        for c in &n.children {
            if let Child::Node(n) = c {
                urls(n, found);
            }
        }
    }

    /// A card of hundreds of pictures loads a few of them.
    #[test]
    fn a_card_loads_a_bounded_number_of_pictures() {
        let images: String = (0..600)
            .map(|i| {
                [
                    "<img style=\"content:url(https://w.zadn.vn/one.jpg?",
                    &(i / 2).to_string(),
                    ")\">",
                ]
                .concat()
            })
            .collect();
        let doc = parse(&format!("<body>{images}</body>")).unwrap();
        let mut found = Vec::new();
        urls(&doc.root, &mut found);
        // Sixteen addresses, each used twice.
        assert_eq!(found.len(), 32);
        assert!(doc.shortened);
    }

    fn depth(n: &Node) -> usize {
        1 + n
            .children
            .iter()
            .map(|c| match c {
                Child::Node(n) => depth(n),
                Child::Text(_) => 0,
            })
            .max()
            .unwrap_or(0)
    }

    fn lays_out(doc: &Doc) {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let laid = layout(ui.painter(), doc, 360.0);
            assert!(laid.size.x.is_finite() && laid.size.y.is_finite());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn documents_that_crashed_the_app_are_read() {
        for html in [
            "<style </style><body><p>a</p></body>",
            "<body><div style=\"color:#\u{e9}1\">a</div></body>",
            "<body><div style=\"color:#a\u{e9}bcd\">a</div></body>",
            "<body><div style=\"font-size:1e30px;width:inf;aspect-ratio:1e38/1e-38\">a</div></body>",
        ] {
            if let Some(doc) = parse(html) {
                lays_out(&doc);
            }
        }
    }

    #[test]
    fn nesting_size_and_count_are_bounded() {
        let deep = format!("<body>{}a", "<div>".repeat(450));
        let doc = parse(&deep).unwrap();
        assert!(depth(&doc.root) <= 34, "{}", depth(&doc.root));
        lays_out(&doc);
        assert!(parse(&"<p>a</p>".repeat(100_000)).is_none(), "too large");
        // Past the number of elements read, and no stack to overflow on the way.
        if let Some(doc) = parse(&format!("<body>{}a", "<div>".repeat(40_000))) {
            lays_out(&doc);
        }
        // Very many selectors of very many declarations, and very many comments.
        let css = format!(
            "<style>{}{}.a{{{}}}</style><body><p class=\"{}\">a</p></body>",
            "/**/".repeat(50_000),
            ".a,".repeat(20_000),
            "gap:1;".repeat(20_000),
            "a ".repeat(2_000),
        );
        assert!(parse(&css).is_some());
    }

    #[test]
    fn a_long_property_name_is_not_copied_into_the_rules() {
        let selectors: Vec<String> = (0..20_000).map(|i| format!(".c{i}")).collect();
        let css = format!("{}{{{}:1}}", selectors.join(","), "p".repeat(370_000));
        let started = std::time::Instant::now();
        let rules = parse_css(&css);
        let took = started.elapsed();
        assert_eq!(rules.len(), 20_000);
        assert!(rules.values().all(Vec::is_empty));
        assert!(took.as_secs() < 8, "{took:?}");
    }

    /// Half a megabyte of each character the parser looks for: none may take long (a search of
    /// the whole rest for every one of them took 13 s).
    #[test]
    fn half_a_megabyte_of_any_special_character_is_read_quickly() {
        let fill = |unit: &str| unit.repeat((500 * 1024) / unit.len());
        let units = [
            "&",
            "<",
            ">",
            ";",
            "{",
            "}",
            "/",
            "*",
            "\"",
            "'",
            "\n",
            "=",
            " ",
            "a<>",
            "x&",
            ":)",
            "\u{1f600}",
            "a</b>",
            "<!",
            "<!--",
            "/*",
            ".a,",
            "a=",
        ];
        for unit in units {
            let body = fill(unit);
            for html in [
                format!("<body>{body}"),
                format!("<style>{body}</style><body>a</body>"),
                format!("<style>.a{{{body}}}</style><body><p class=a>a</p></body>"),
                format!("<body><p style=\"{body}\" class=\"{body}\">a</p></body>"),
            ] {
                if html.len() > 512 * 1024 {
                    continue;
                }
                let started = std::time::Instant::now();
                if let Some(doc) = parse(&html) {
                    lays_out(&doc);
                }
                // Far above what a linear pass takes in a debug build, far below a quadratic one.
                let took = started.elapsed();
                assert!(took.as_secs() < 8, "{unit:?}: {took:?}");
            }
        }
    }

    /// Many elements that each take every large rule.
    #[test]
    fn styles_times_elements_is_bounded() {
        let classes: Vec<String> = (0..16).map(|i| format!("c{i}")).collect();
        let selectors: Vec<String> = classes.iter().map(|c| format!(".{c}")).collect();
        let decl = format!("padding:{};", "1 ".repeat(1000));
        let html = format!(
            "<style>{}{{{}}}</style><body>{}</body>",
            selectors.join(","),
            decl.repeat(128),
            format!("<p class=\"{}\">a</p>", classes.join(" ")).repeat(1000),
        );
        let doc = parse(&html).unwrap();
        assert!(doc.shortened);
        lays_out(&doc);
    }

    #[test]
    fn a_long_card_says_it_is_shortened() {
        let doc = parse(&format!("<body><p>{}</p></body>", "a ".repeat(10_000))).unwrap();
        assert!(doc.shortened);
        let doc = parse(&format!("<body>{}</body>", "a<br>".repeat(2_000))).unwrap();
        assert!(doc.shortened);
        assert!(doc.root.children.len() <= 500);
        assert!(!parse("<body><p>a</p></body>").unwrap().shortened);
    }

    /// Seeded damage to a small card.
    #[test]
    fn damaged_documents_do_not_panic() {
        const PIECES: [&str; 14] = [
            "<", ">", "</", "\"", "'", "=", "{", "}", "/*", "#", "&", ";", "\u{e9}", "<style",
        ];
        let sample = "<style>.a{color:#abc;width:50%}</style><body><div class=\"a\" style=\"\
                      padding:1px 2px\"><p>xin ch\u{e0}o &amp; &#x1F600;</p><img src=x></div></body>";
        let rounds = std::env::var("ZALOR_FUZZ_ROUNDS")
            .ok()
            .and_then(|r| r.parse().ok())
            .unwrap_or(4000_u64);
        let chars: Vec<char> = sample.chars().collect();
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for _ in 0..rounds {
            let mut doc: Vec<String> = chars.iter().map(ToString::to_string).collect();
            for _ in 0..=next(8) {
                let at = next(doc.len());
                doc[at] = PIECES[next(PIECES.len())].to_owned();
            }
            let _ = parse(&doc.concat());
        }
    }
}

#[cfg(test)]
mod address_tests {
    use super::*;

    /// A document outside Zalo is not asked for until the user presses.
    #[test]
    fn a_foreign_document_waits_for_the_user() {
        let url = "https://card.example.com/layout";
        assert!(!may_load(url));
        assert!(lookup(url).is_none());
        REGISTRY.with(|r| assert!(r.borrow().wanted.is_empty()));
        assert_eq!(crate::media::shown_host(None, url), "card.example.com");
        allow(url);
        assert!(lookup(url).is_none());
        REGISTRY.with(|r| assert_eq!(r.borrow().wanted, [url]));
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    /// The place of a waiting picture is a button: a screen reader is told whose it is.
    #[test]
    fn a_waiting_picture_has_a_name() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(160.0, 90.0));
            held_picture(ui, "https://pictures.example.test/a.png", rect);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("a tree");
        assert!(update.nodes.iter().any(|(_, n)| {
            n.role() == egui::Role::Button
                && n.label()
                    .is_some_and(|l| l.contains("pictures.example.test"))
        }));
    }
}
