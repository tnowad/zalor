//! A widget template's CSS and HTML, read into a tree.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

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
        return p.trim().parse().map_or(Dim::Auto, Dim::Pct);
    }
    v.trim_end_matches("px")
        .trim()
        .parse()
        .map_or(Dim::Auto, Dim::Px)
}

pub(super) fn px(v: &str) -> f32 {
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
    if let Some(hex) = v.strip_prefix('#') {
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
                "font-size" => self.font_size = Some(px(v)).filter(|s| *s > 0.0),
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
                        .map(|(w, h)| w / h);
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
                "flex-grow" => self.grow = v.parse().unwrap_or(0.0),
                "flex" => {
                    self.grow = v
                        .split_whitespace()
                        .next()
                        .and_then(|g| g.parse().ok())
                        .unwrap_or(0.0);
                }
                "gap" | "row-gap" | "column-gap" => self.gap = px(v),
                "text-align" => self.center = v == "center",
                "align-items" | "justify-content" => self.center |= v == "center",
                _ => {}
            }
        }
    }
}

pub(super) type Decls = Vec<(String, String)>;

/// The rules of a `<style>` block: class name to declarations (class selectors only; a rule with
/// several selectors applies to each).
pub fn parse_css(css: &str) -> HashMap<String, Decls> {
    let mut out: HashMap<String, Decls> = HashMap::new();
    let mut css = css.to_owned();
    while let Some(start) = css.find("/*") {
        let end = css[start..].find("*/").map_or(css.len(), |e| start + e + 2);
        css.replace_range(start..end, "");
    }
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
                Some((p.trim().to_ascii_lowercase(), v.to_owned()))
            })
            .collect();
        for sel in selectors.split(',') {
            if let Some(name) = sel.trim().strip_prefix('.')
                && !name.contains([' ', '.', ':', '>', '['])
            {
                out.entry(name.to_owned())
                    .or_default()
                    .extend(decls.iter().cloned());
            }
        }
        rest = &rest[open + close + 1..];
    }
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
}

pub(super) const VOID: &[&str] = &["img", "meta", "br", "hr", "input", "link", "source"];

pub(super) fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|e| *e <= 8) else {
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
pub(super) fn attributes(tag: &str) -> Vec<(String, String)> {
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

pub(super) fn inline_decls(style: &str) -> Decls {
    style
        .split(';')
        .filter_map(|d| {
            let (p, v) = d.split_once(':')?;
            Some((p.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect()
}

pub(super) fn element_style(
    tag: &str,
    attrs: &[(String, String)],
    rules: &HashMap<String, Decls>,
) -> (Style, Style) {
    let mut light = Style {
        // `div` and `p` stack their children; the CSS says `flex-direction` explicitly.
        row: false,
        ..Style::default()
    };
    if tag == "p" || tag == "span" {
        light.bold = None;
    }
    let mut dark = Style::default();
    let classes: Vec<&str> = attrs
        .iter()
        .find(|(n, _)| n == "class")
        .map(|(_, v)| v.split_whitespace().collect())
        .unwrap_or_default();
    for class in &classes {
        if let Some(d) = rules.get(*class) {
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
        if let Some(d) = rules.get(&format!("{class}--theme-dark")) {
            dark.apply(d);
        }
    }
    (light, dark)
}

/// Parses a widget document, or `None` when it has no body content.
#[expect(clippy::too_many_lines, reason = "one pass over the markup")]
pub fn parse(html: &str) -> Option<Doc> {
    // The style rules first, wherever the block is.
    let mut css = String::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(s) = lower[at..].find("<style") {
        let open = at + s;
        let Some(gt) = lower[open..].find('>') else {
            break;
        };
        let end = lower[open..]
            .find("</style>")
            .map_or(html.len(), |e| open + e);
        css.push_str(&html[open + gt + 1..end]);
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
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut stack, rest);
            break;
        };
        push_text(&mut stack, &rest[..lt]);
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
        let (light, dark) = element_style(&name, &attrs, &rules);
        let node = Node {
            tag: name.clone(),
            light,
            dark,
            children: Vec::new(),
        };
        if self_closing || VOID.contains(&name.as_str()) {
            stack.last_mut()?.children.push(Child::Node(node));
        } else {
            stack.push(node);
        }
    }
    while stack.len() > 1 {
        let done = stack.pop()?;
        stack.last_mut()?.children.push(Child::Node(done));
    }
    let root = stack.pop()?;
    has_content(&root).then_some(Doc { root })
}

pub(super) fn push_text(stack: &mut [Node], text: &str) {
    let t = decode_entities(text);
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if !t.is_empty()
        && let Some(top) = stack.last_mut()
    {
        top.children.push(Child::Text(t));
    }
}

pub(super) fn has_content(n: &Node) -> bool {
    n.children.iter().any(|c| match c {
        Child::Text(t) => !t.trim().is_empty(),
        Child::Node(n) => (n.tag == "img" && n.light.image.is_some()) || has_content(n),
    })
}

// ---- layout ------------------------------------------------------------------------------------
