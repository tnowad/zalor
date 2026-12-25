//! A widget template's CSS and HTML, read into a tree.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use std::collections::HashSet;

use super::*;

// The document comes from whoever sent the message, so everything in it is bounded: the layout
// walks the tree by recursion (as does dropping it), and each element reads the rules of its
// classes.
const MAX_HTML: usize = 512 * 1024;
const MAX_DEPTH: usize = 32;
/// Elements and runs of text together, and characters of text: the card is measured and drawn
/// again on frames, so what is in it decides how long a frame takes.
const MAX_NODES: usize = 500;
/// Distinct picture addresses one card loads: each is a download and a picture in memory.
const MAX_PICTURES: usize = 16;
const MAX_TEXT: usize = 4000;
/// Declarations kept for all rules together, and bytes of declarations applied to all elements.
const MAX_RULE_DECLS: usize = 20_000;
const MAX_STYLE_WORK: usize = 4 << 20;
/// Declarations kept for one class name, and class names read from one element.
const MAX_DECLS: usize = 128;
const MAX_CLASSES: usize = 16;
/// The longest CSS value read (a picture's address among them).
const MAX_VALUE: usize = 2048;
/// No length or weight in a card is larger.
const MAX_LENGTH: f32 = 4096.0;
const MAX_FONT: f32 = 64.0;

/// A number from the document, kept to a size a card can use.
fn number(v: &str) -> Option<f32> {
    let n: f32 = v.parse().ok()?;
    n.is_finite().then(|| n.clamp(-MAX_LENGTH, MAX_LENGTH))
}

/// A length: pixels, a percentage of the parent, or not set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Dim {
    #[default]
    Auto,
    Px(f32),
    Pct(f32),
}

impl Dim {
    pub(super) fn resolve(self, parent: f32) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(v) => Some(v),
            Self::Pct(p) => Some(parent * p / 100.0),
        }
    }
}

/// What the layout reads of a node's CSS.
#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "a flat bag of CSS flags")]
pub struct Style {
    pub row: bool,
    pub width: Dim,
    pub height: Dim,
    pub max_width: Dim,
    /// top, right, bottom, left.
    pub padding: [f32; 4],
    pub margin: [f32; 4],
    pub background: Option<Color32>,
    pub color: Option<Color32>,
    pub font_size: Option<f32>,
    pub bold: Option<bool>,
    pub radius: f32,
    pub aspect: Option<f32>,
    pub image: Option<String>,
    pub absolute: bool,
    pub hidden: bool,
    pub grow: f32,
    pub gap: f32,
    pub center: bool,
}

/// Parses a CSS length ("12px", "50%", "15", "0").
pub(super) fn dim(v: &str) -> Dim {
    let v = v.trim();
    if let Some(p) = v.strip_suffix('%') {
        return number(p.trim()).map_or(Dim::Auto, Dim::Pct);
    }
    number(v.trim_end_matches("px").trim()).map_or(Dim::Auto, Dim::Px)
}

fn px(v: &str) -> f32 {
    match dim(v) {
        Dim::Px(v) => v,
        _ => 0.0,
    }
}

/// `1`, `2`, `3` or `4` values of a shorthand, as top, right, bottom, left.
#[expect(clippy::many_single_char_names, reason = "CSS side shorthands")]
pub(super) fn sides(v: &str) -> [f32; 4] {
    let n: Vec<f32> = v.split_whitespace().map(px).collect();
    match n.as_slice() {
        [a] => [*a; 4],
        [v, h] => [*v, *h, *v, *h],
        [t, h, b] => [*t, *h, *b, *h],
        [t, r, b, l, ..] => [*t, *r, *b, *l],
        [] => [0.0; 4],
    }
}

/// A CSS colour: `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()` and a few names.
#[expect(
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "channel values are clamped to 0..=255 first"
)]
pub fn color(v: &str) -> Option<Color32> {
    let v = v.trim().to_ascii_lowercase();
    // Sliced by byte below, which only ASCII allows.
    if let Some(hex) = v.strip_prefix('#').filter(|h| h.is_ascii()) {
        let h = |s: &str| u8::from_str_radix(s, 16).ok();
        return match hex.len() {
            3 => {
                let d = |i: usize| h(&hex[i..=i].repeat(2));
                Some(Color32::from_rgb(d(0)?, d(1)?, d(2)?))
            }
            6 => Some(Color32::from_rgb(
                h(&hex[0..2])?,
                h(&hex[2..4])?,
                h(&hex[4..6])?,
            )),
            8 => Some(Color32::from_rgba_unmultiplied(
                h(&hex[0..2])?,
                h(&hex[2..4])?,
                h(&hex[4..6])?,
                h(&hex[6..8])?,
            )),
            _ => None,
        };
    }
    if let Some(args) = v
        .strip_prefix("rgba(")
        .or_else(|| v.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let n: Vec<f32> = args
            .split([',', ' ', '/'])
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.trim_end_matches('%').parse().ok())
            .collect();
        let c = |i: usize| n.get(i).map(|v| v.round().clamp(0.0, 255.0) as u8);
        let a = n
            .get(3)
            .map_or(255, |a| (a.clamp(0.0, 1.0) * 255.0).round() as u8);
        return Some(Color32::from_rgba_unmultiplied(c(0)?, c(1)?, c(2)?, a));
    }
    Some(match v.as_str() {
        "white" => Color32::WHITE,
        "black" => Color32::BLACK,
        "transparent" => Color32::TRANSPARENT,
        "red" => Color32::RED,
        "gray" | "grey" => Color32::GRAY,
        _ => return None,
    })
}

impl Style {
    /// Applies `prop: value` declarations over this style.
    pub fn apply(&mut self, decls: &[(String, String)]) {
        for (prop, value) in decls {
            let v = value.trim();
            if v.len() > MAX_VALUE {
                continue;
            }
            match prop.as_str() {
                "flex-direction" => self.row = v.starts_with("row"),
                "width" => self.width = dim(v),
                "height" => self.height = dim(v),
                "max-width" => self.max_width = dim(v),
                "padding" => self.padding = sides(v),
                "padding-top" => self.padding[0] = px(v),
                "padding-right" => self.padding[1] = px(v),
                "padding-bottom" => self.padding[2] = px(v),
                "padding-left" => self.padding[3] = px(v),
                "margin" => self.margin = sides(v),
                "margin-top" => self.margin[0] = px(v),
                "margin-right" => self.margin[1] = px(v),
                "margin-bottom" => self.margin[2] = px(v),
                "margin-left" => self.margin[3] = px(v),
                "background-color" | "background" => self.background = color(v),
                "color" => self.color = color(v),
                "font-size" => {
                    self.font_size = Some(px(v).min(MAX_FONT)).filter(|s| *s > 0.0);
                }
                "font-weight" => {
                    self.bold = Some(matches!(
                        v,
                        "bold" | "bolder" | "medium" | "600" | "700" | "800"
                    ));
                }
                "border-radius" => self.radius = sides(v).into_iter().fold(0.0, f32::max),
                "border-top-left-radius" | "border-top-right-radius" => {
                    self.radius = self.radius.max(px(v));
                }
                "aspect-ratio" => {
                    let mut parts = v.split('/').map(|p| p.trim().parse::<f32>().ok());
                    let w = parts.next().flatten();
                    let h = parts.next().flatten().or(Some(1.0));
                    self.aspect = w
                        .zip(h)
                        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
                        .map(|(w, h)| (w / h).clamp(0.05, 20.0));
                }
                "content" => {
                    if let Some(url) = v
                        .strip_prefix("url(")
                        .and_then(|u| u.strip_suffix(')'))
                        .map(|u| u.trim().trim_matches(['"', '\'']))
                    {
                        self.image = Some(url.to_owned());
                    }
                }
                "position" => self.absolute = v == "absolute",
                "display" => self.hidden = v == "none",
                "flex-grow" => self.grow = number(v).unwrap_or(0.0),
                "flex" => {
                    self.grow = v.split_whitespace().next().and_then(number).unwrap_or(0.0);
                }
                "gap" | "row-gap" | "column-gap" => self.gap = px(v),
                "text-align" => self.center = v == "center",
                "align-items" | "justify-content" => self.center |= v == "center",
                _ => {}
            }
        }
    }
}

type Decls = Vec<(String, String)>;

/// The rules of a `<style>` block: class name to declarations (class selectors only; a rule with
/// several selectors applies to each).
pub fn parse_css(css: &str) -> HashMap<String, Decls> {
    let mut out: HashMap<String, Decls> = HashMap::new();
    let css = without_comments(css);
    let mut kept = 0;
    let mut rest = css.as_str();
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let selectors = &rest[..open];
        let body = &rest[open + 1..open + close];
        let decls: Decls = body
            .split(';')
            .filter_map(|d| {
                let (p, v) = d.split_once(':')?;
                let v = v.trim();
                // `url(https://…)` has a colon of its own: split_once keeps it in the value.
                (v.len() <= MAX_VALUE && p.trim().len() <= 64)
                    .then(|| (p.trim().to_ascii_lowercase(), v.to_owned()))
            })
            .take(MAX_DECLS)
            .collect();
        for sel in selectors.split(',') {
            if let Some(name) = sel.trim().strip_prefix('.')
                && !name.contains([' ', '.', ':', '>', '['])
            {
                let rule = out.entry(name.to_owned()).or_default();
                let room = MAX_DECLS
                    .saturating_sub(rule.len())
                    .min(MAX_RULE_DECLS - kept);
                let before = rule.len();
                rule.extend(decls.iter().take(room).cloned());
                kept += rule.len() - before;
            }
        }
        rest = &rest[open + close + 1..];
    }
    out
}

/// `css` without its `/* */` comments, in one pass.
fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, comment)) = rest.split_once("/*") {
        out.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

// ---- HTML --------------------------------------------------------------------------------------

/// One element of the card's tree, with its light and dark styles resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub tag: String,
    pub light: Style,
    pub dark: Style,
    pub children: Vec<Child>,
}

#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a node is a few hundred bytes and there are a handful per card"
)]
pub enum Child {
    Node(Node),
    Text(String),
}

/// A parsed widget document.
#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub root: Node,
    /// Something was left out to keep the card small.
    pub shortened: bool,
}

const VOID: &[&str] = &["img", "meta", "br", "hr", "input", "link", "source"];

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Only the next few bytes: searching all that follows for every `&` is quadratic.
        let Some(end) = rest.bytes().take(9).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            e => e
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        if let Some(c) = decoded {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// `name="value"` pairs of a tag's attribute text.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq]
            .split_whitespace()
            .last()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let (value, tail) = if let Some(q @ ('"' | '\'')) = after.chars().next() {
            match after[1..].find(q) {
                Some(end) => (&after[1..=end], &after[end + 2..]),
                None => (&after[1..], ""),
            }
        } else {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        out.push((name, decode_entities(value)));
        rest = tail;
    }
    out
}

fn inline_decls(style: &str) -> Decls {
    style
        .split(';')
        .filter_map(|d| {
            let (p, v) = d.split_once(':')?;
            Some((p.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect()
}

fn element_style(
    tag: &str,
    attrs: &[(String, String)],
    rules: &HashMap<String, Decls>,
    work: &mut usize,
) -> (Style, Style) {
    // Whether the budget still allows these declarations.
    let mut afford = |decls: &Decls| {
        let cost: usize = decls.iter().map(|(p, v)| p.len() + v.len()).sum();
        let ok = cost <= *work;
        *work = if ok { *work - cost } else { 0 };
        ok
    };
    let mut light = Style {
        // `div` and `p` stack their children; the CSS says `flex-direction` explicitly.
        row: false,
        ..Style::default()
    };
    if tag == "p" || tag == "span" {
        light.bold = None;
    }
    let mut dark = Style::default();
    let mut classes: Vec<&str> = attrs
        .iter()
        .find(|(n, _)| n == "class")
        .map(|(_, v)| v.split_whitespace().take(MAX_CLASSES).collect())
        .unwrap_or_default();
    // A class named twice says nothing new.
    let mut seen = HashSet::new();
    classes.retain(|c| seen.insert(*c));
    for class in &classes {
        if let Some(d) = rules.get(*class)
            && afford(d)
        {
            light.apply(d);
        }
    }
    let inline = attrs
        .iter()
        .find(|(n, _)| n == "style")
        .map(|(_, v)| inline_decls(v))
        .unwrap_or_default();
    light.apply(&inline);
    // The dark theme is the light style with the `--theme-dark` rules of the same classes on top.
    dark.clone_from(&light);
    for class in &classes {
        if let Some(d) = rules.get(&format!("{class}--theme-dark"))
            && afford(d)
        {
            dark.apply(d);
        }
    }
    (light, dark)
}

/// Parses a widget document, or `None` when it has no body content.
#[expect(clippy::too_many_lines, reason = "one pass over the markup")]
pub fn parse(html: &str) -> Option<Doc> {
    if html.len() > MAX_HTML {
        return None;
    }
    // The style rules first, wherever the block is.
    let mut css = String::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(s) = lower[at..].find("<style") {
        let open = at + s;
        let Some(gt) = lower[open..].find('>') else {
            break;
        };
        let start = open + gt + 1;
        let end = lower[start..]
            .find("</style>")
            .map_or(html.len(), |e| start + e);
        css.push_str(&html[start..end]);
        css.push('\n');
        at = end;
    }
    let rules = parse_css(&css);
    let body_start = lower
        .find("<body")
        .and_then(|b| lower[b..].find('>').map(|g| b + g + 1))
        .unwrap_or(0);
    let body_end = lower.rfind("</body>").unwrap_or(html.len());
    let src = &html[body_start..body_end.max(body_start)];

    let mut stack: Vec<Node> = vec![Node {
        tag: "root".into(),
        light: Style::default(),
        dark: Style::default(),
        children: Vec::new(),
    }];
    let mut rest = src;
    let mut skip_until: Option<&str> = None;
    let mut budget = Budget {
        nodes: MAX_NODES,
        text: MAX_TEXT,
        work: MAX_STYLE_WORK,
        cut: false,
    };
    while !rest.is_empty() {
        if budget.nodes == 0 {
            budget.cut = true;
            break;
        }
        let Some(lt) = rest.find('<') else {
            push_text(&mut stack, rest, &mut budget);
            break;
        };
        push_text(&mut stack, &rest[..lt], &mut budget);
        rest = &rest[lt..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag_src = &rest[1..gt];
        rest = &rest[gt + 1..];
        if let Some(until) = skip_until {
            if tag_src.starts_with('/') && tag_src[1..].trim().eq_ignore_ascii_case(until) {
                skip_until = None;
            }
            continue;
        }
        if tag_src.starts_with('!') {
            continue;
        }
        if let Some(close) = tag_src.strip_prefix('/') {
            let name = close.trim().to_ascii_lowercase();
            if let Some(pos) = stack.iter().rposition(|n| n.tag == name)
                && pos > 0
            {
                while stack.len() > pos {
                    let done = stack.pop()?;
                    stack.last_mut()?.children.push(Child::Node(done));
                }
            }
            continue;
        }
        let self_closing = tag_src.ends_with('/');
        let tag_src = tag_src.trim_end_matches('/');
        let name_end = tag_src.find(char::is_whitespace).unwrap_or(tag_src.len());
        let name = tag_src[..name_end].to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "script" | "style" | "head" | "zinstant-attr-theme" | "title"
        ) {
            skip_until = Some(match name.as_str() {
                "script" => "script",
                "style" => "style",
                "head" => "head",
                "title" => "title",
                _ => "zinstant-attr-theme",
            });
            continue;
        }
        let attrs = attributes(&tag_src[name_end..]);
        let (light, dark) = element_style(&name, &attrs, &rules, &mut budget.work);
        budget.nodes = budget.nodes.saturating_sub(1);
        let node = Node {
            tag: name.clone(),
            light,
            dark,
            children: Vec::new(),
        };
        // Past the deepest level an element is kept as a leaf: what is in it stays beside it.
        if self_closing || VOID.contains(&name.as_str()) || stack.len() >= MAX_DEPTH {
            stack.last_mut()?.children.push(Child::Node(node));
        } else {
            stack.push(node);
        }
    }
    while stack.len() > 1 {
        let done = stack.pop()?;
        stack.last_mut()?.children.push(Child::Node(done));
    }
    let mut root = stack.pop()?;
    limit_pictures(&mut root, &mut HashSet::new(), &mut budget.cut);
    has_content(&root).then_some(Doc {
        root,
        shortened: budget.cut || budget.work == 0,
    })
}

/// What a document may still add to the card.
struct Budget {
    nodes: usize,
    text: usize,
    work: usize,
    cut: bool,
}

fn push_text(stack: &mut [Node], text: &str, budget: &mut Budget) {
    let t = decode_entities(text);
    let mut t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return;
    }
    if budget.nodes == 0 || budget.text == 0 {
        budget.cut = true;
        return;
    }
    if let Some((end, _)) = t.char_indices().nth(budget.text) {
        t.truncate(end);
        budget.cut = true;
    }
    budget.text -= t.chars().count();
    budget.nodes -= 1;
    if let Some(top) = stack.last_mut() {
        top.children.push(Child::Text(t));
    }
}

/// Takes away the pictures past [`MAX_PICTURES`] addresses.
fn limit_pictures(node: &mut Node, seen: &mut HashSet<String>, cut: &mut bool) {
    for style in [&mut node.light, &mut node.dark] {
        if let Some(url) = &style.image
            && !seen.contains(url)
        {
            if seen.len() < MAX_PICTURES {
                seen.insert(url.clone());
            } else {
                style.image = None;
                *cut = true;
            }
        }
    }
    for child in &mut node.children {
        if let Child::Node(child) = child {
            limit_pictures(child, seen, cut);
        }
    }
}

fn has_content(n: &Node) -> bool {
    n.children.iter().any(|c| match c {
        Child::Text(t) => !t.trim().is_empty(),
        Child::Node(n) => (n.tag == "img" && n.light.image.is_some()) || has_content(n),
    })
}

// ---- layout ------------------------------------------------------------------------------------
