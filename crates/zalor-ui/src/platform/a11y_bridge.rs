//! egui's accessibility tree as the flat list of virtual views Android wants, and what a screen
//! reader asks of one of them as egui's input. `InputLayer.java` shows the list to `TalkBack`;
//! `android_a11y` carries it there. Nothing here is Android code, so it is tested on the desktop.
//!
//! The tree is what the screens drew, so hidden chats and a locked app's content are not in it.

use std::collections::{HashMap, HashSet};

use egui::accesskit::{
    Action, ActionData, ActionRequest, Affine, Live, Node, NodeId, Rect, Role, Toggled, TreeId,
    TreeUpdate,
};
use egui::{Event, Modifiers, PointerButton, pos2, vec2};

/// The most virtual views, and the most characters of one text, that are handed over.
const MOST_NODES: usize = 1500;
const MOST_CHARS: usize = 4000;
/// How deep the tree is followed.
const MOST_DEPTH: usize = 64;

/// The numbers `A11yTree.java` knows.
pub(crate) mod role {
    pub const OTHER: i32 = 0;
    pub const TEXT: i32 = 1;
    pub const BUTTON: i32 = 2;
    pub const CHECKBOX: i32 = 3;
    pub const SWITCH: i32 = 4;
    pub const RADIO: i32 = 5;
    pub const EDIT: i32 = 6;
    pub const SLIDER: i32 = 7;
    pub const IMAGE: i32 = 8;
    pub const PROGRESS: i32 = 9;
    pub const DIALOG: i32 = 10;
    /// Holds the views that scroll together.
    pub const LIST: i32 = 11;
}

pub(crate) mod flag {
    pub const CLICKABLE: i32 = 1;
    pub const FOCUSABLE: i32 = 2;
    pub const CHECKABLE: i32 = 4;
    pub const CHECKED: i32 = 8;
    pub const SELECTED: i32 = 16;
    pub const DISABLED: i32 = 32;
    pub const PASSWORD: i32 = 64;
    pub const HEADING: i32 = 128;
    pub const MULTILINE: i32 = 256;
}

/// What a screen reader asks of one view (`A11yTree.java`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Click,
    LongClick,
    Focus,
    SetText,
    ScrollForward,
    ScrollBack,
    Show,
}

impl Ask {
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Click,
            1 => Self::LongClick,
            2 => Self::Focus,
            3 => Self::SetText,
            4 => Self::ScrollForward,
            5 => Self::ScrollBack,
            6 => Self::Show,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct VNode {
    pub id: i32,
    /// -1 for a child of the window.
    pub parent: i32,
    pub role: i32,
    pub flags: i32,
    /// Left, top, right, bottom in the window's pixels.
    pub bounds: [i32; 4],
    /// The text field's selection in UTF-16 units; -1 where there is none.
    pub selection: [i32; 2],
    /// What is read: the label, and the description after it.
    pub name: String,
    /// A text field's content.
    pub text: String,
    pub hint: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    /// In the order a swipe walks them; a parent comes before its children.
    pub nodes: Vec<VNode>,
    /// The view that has the keyboard, or -1.
    pub focus: i32,
}

#[derive(Default)]
pub(crate) struct Bridge {
    ids: HashMap<NodeId, i32>,
    nodes: HashMap<i32, (NodeId, [i32; 4])>,
    next: i32,
    last: Option<Snapshot>,
    /// What each live region said last.
    live: HashMap<NodeId, String>,
    /// Whether a tree was looked at since the reader came: what is live then is not news.
    seen: bool,
}

/// What changed with one pass.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Change {
    /// The new list, if it differs from the last one.
    pub snapshot: Option<Snapshot>,
    /// What is to be said without being asked.
    pub announce: Vec<String>,
}

struct Walk<'a> {
    all: HashMap<NodeId, &'a Node>,
    out: Vec<VNode>,
    ids: &'a mut HashMap<NodeId, i32>,
    seen: HashMap<i32, (NodeId, [i32; 4])>,
    next: &'a mut i32,
    window: Option<Rect>,
}

impl Bridge {
    /// Takes the tree of the pass just drawn.
    pub fn update(&mut self, update: &TreeUpdate) -> Change {
        let all: HashMap<NodeId, &Node> = update.nodes.iter().map(|(id, n)| (*id, n)).collect();
        let Some(tree) = &update.tree else {
            return Change::default();
        };
        let root = tree.root;
        let Some(&root_node) = all.get(&root) else {
            return Change::default();
        };
        let announce = self.announcements(update);
        let transform = root_node.transform().copied().unwrap_or(Affine::IDENTITY);
        let window = root_node.bounds().map(|r| transform.transform_rect_bbox(r));
        let mut walk = Walk {
            all,
            out: Vec::new(),
            ids: &mut self.ids,
            seen: HashMap::new(),
            next: &mut self.next,
            window,
        };
        let children = root_node.children();
        // Behind a modal nothing can be reached: it and what was drawn after it stay.
        let from = children
            .iter()
            .rposition(|c| walk.has_modal(*c, 0))
            .unwrap_or(0);
        for child in &children[from..] {
            walk.node(*child, -1, transform, 0);
        }
        let focus = walk
            .ids
            .get(&update.focus)
            .copied()
            .filter(|id| walk.seen.contains_key(id))
            .unwrap_or(-1);
        let snapshot = Snapshot {
            nodes: in_reading_order(into_lists(walk.out)),
            focus,
        };
        self.nodes = walk.seen;
        if self.ids.len() > 4 * MOST_NODES {
            let kept: HashSet<NodeId> = self.nodes.values().map(|(n, _)| *n).collect();
            self.ids.retain(|n, _| kept.contains(n));
        }
        if self.last.as_ref() == Some(&snapshot) {
            return Change {
                snapshot: None,
                announce,
            };
        }
        self.last = Some(snapshot.clone());
        Change {
            snapshot: Some(snapshot),
            announce,
        }
    }

    fn announcements(&mut self, update: &TreeUpdate) -> Vec<String> {
        let mut live = HashMap::new();
        let mut said = Vec::new();
        for (id, node) in &update.nodes {
            if node.is_hidden() || matches!(node.live(), None | Some(Live::Off)) {
                continue;
            }
            let text = clip(node.value().or_else(|| node.label()).unwrap_or_default());
            if self.seen && !text.is_empty() && self.live.get(id) != Some(&text) {
                said.push(text.clone());
            }
            live.insert(*id, text);
        }
        self.live = live;
        self.seen = true;
        said
    }

    /// Egui's input for what was asked of view `id`; `ppp` is pixels per point.
    pub fn ask(&self, id: i32, ask: Ask, text: &str, ppp: f32) -> Vec<Event> {
        let Some(&(target, rect)) = self.nodes.get(&id) else {
            return Vec::new();
        };
        #[expect(clippy::cast_precision_loss, reason = "pixels of a screen")]
        let [left, top, right, bottom] = rect.map(|v| v as f32 / ppp);
        let centre = pos2(f32::midpoint(left, right), f32::midpoint(top, bottom));
        let request = |action, data| {
            Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: target,
                data,
            })
        };
        let button = |pressed| Event::PointerButton {
            pos: centre,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let wheel = |up: f32| {
            let height = bottom - top;
            vec![
                Event::PointerMoved(centre),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, up * (height * 0.8).max(120.0)),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
                Event::PointerGone,
            ]
        };
        match ask {
            Ask::Click => vec![request(Action::Click, None)],
            // Every context menu answers to the other button.
            Ask::LongClick => vec![
                Event::PointerMoved(centre),
                button(true),
                button(false),
                Event::PointerGone,
            ],
            Ask::Focus => vec![request(Action::Focus, None)],
            Ask::SetText => vec![
                request(Action::Focus, None),
                request(Action::SetValue, Some(ActionData::Value(clip(text).into()))),
            ],
            Ask::ScrollForward => wheel(-1.0),
            Ask::ScrollBack => wheel(1.0),
            Ask::Show => vec![request(Action::ScrollIntoView, None)],
        }
    }

    /// The reader left: the next one gets the whole tree.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

/// Moves each view into the smallest list it lies in, behind that list; an empty list goes.
fn into_lists(mut nodes: Vec<VNode>) -> Vec<VNode> {
    let lists: Vec<(i32, [i32; 4])> = nodes
        .iter()
        .filter(|n| n.role == role::LIST)
        .map(|n| (n.id, n.bounds))
        .collect();
    if lists.is_empty() {
        return nodes;
    }
    let area = |b: [i32; 4]| i64::from(b[2] - b[0]) * i64::from(b[3] - b[1]);
    let mut members: HashMap<i32, Vec<VNode>> = HashMap::new();
    let mut rest = Vec::with_capacity(nodes.len());
    // The list a top-level view went to takes what is inside that view too.
    let mut taken = None;
    for mut node in nodes.drain(..) {
        if node.role == role::LIST {
            node.parent = -1;
            taken = None;
            rest.push(node);
            continue;
        }
        if node.parent == -1 {
            let [left, top, right, bottom] = node.bounds;
            let (x, y) = (i32::midpoint(left, right), i32::midpoint(top, bottom));
            taken = lists
                .iter()
                .filter(|(_, [l, t, r, b])| (*l..*r).contains(&x) && (*t..*b).contains(&y))
                .min_by_key(|(_, b)| area(*b))
                .map(|(id, _)| *id);
            if let Some(list) = taken {
                node.parent = list;
            }
        }
        match taken {
            Some(list) => members.entry(list).or_default().push(node),
            None => rest.push(node),
        }
    }
    let mut out = Vec::with_capacity(rest.len());
    for node in rest {
        if node.role == role::LIST {
            if let Some(inside) = members.remove(&node.id) {
                out.push(node);
                out.extend(inside);
            }
        } else {
            out.push(node);
        }
    }
    out
}

/// The views at the top level, with what is in them, in the order they are read: column by
/// column, then from the top, then from the left. egui draws the bars before what is between
/// them. Views that overlap keep the order they were drawn in, which is what a finger finds.
fn in_reading_order(nodes: Vec<VNode>) -> Vec<VNode> {
    let mut groups: Vec<Vec<VNode>> = Vec::new();
    for node in nodes {
        match groups.last_mut() {
            Some(group) if node.parent != -1 => group.push(node),
            _ => groups.push(vec![node]),
        }
    }
    let boxes: Vec<[i32; 4]> = groups.iter().map(|g| g[0].bounds).collect();
    let mut order = Vec::with_capacity(groups.len());
    cut((0..groups.len()).collect(), &boxes, &mut order, 0);
    order
        .into_iter()
        .flat_map(|i| std::mem::take(&mut groups[i]))
        .collect()
}

/// Splits `part` where a straight line crosses nothing, and each half again.
fn cut(part: Vec<usize>, boxes: &[[i32; 4]], out: &mut Vec<usize>, depth: usize) {
    if part.len() < 2 || depth > MOST_DEPTH {
        out.extend(part);
        return;
    }
    let height = |part: &[usize]| {
        let top = part.iter().map(|&i| boxes[i][1]).min().unwrap_or(0);
        let bottom = part.iter().map(|&i| boxes[i][3]).max().unwrap_or(0);
        bottom - top
    };
    let whole = height(&part);
    // Panes first: two sides that are both tall. Then rows, then what is side by side.
    for (axis, tall) in [(0, true), (1, false), (0, false)] {
        let mut sorted = part.clone();
        sorted.sort_by_key(|&i| boxes[i][axis]);
        let mut end = i32::MIN;
        for at in 0..sorted.len() {
            let start = boxes[sorted[at]][axis];
            if at > 0
                && start >= end
                && (!tall
                    || [&sorted[..at], &sorted[at..]]
                        .iter()
                        .all(|side| height(side) * 2 > whole))
            {
                // Each side again in the order drawn.
                let (mut first, mut second) = (sorted[..at].to_vec(), sorted[at..].to_vec());
                first.sort_unstable();
                second.sort_unstable();
                cut(first, boxes, out, depth + 1);
                cut(second, boxes, out, depth + 1);
                return;
            }
            end = end.max(boxes[sorted[at]][axis + 2]);
        }
    }
    out.extend(part);
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(MOST_CHARS) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

fn role_of(role: Role) -> i32 {
    match role {
        Role::Label | Role::Paragraph | Role::Heading => role::TEXT,
        Role::Button | Role::DefaultButton | Role::Link | Role::Tab | Role::MenuItem => {
            role::BUTTON
        }
        Role::CheckBox | Role::MenuItemCheckBox => role::CHECKBOX,
        Role::Switch => role::SWITCH,
        Role::RadioButton | Role::MenuItemRadio => role::RADIO,
        Role::TextInput
        | Role::MultilineTextInput
        | Role::PasswordInput
        | Role::SearchInput
        | Role::EmailInput
        | Role::NumberInput
        | Role::PhoneNumberInput
        | Role::UrlInput
        | Role::DateInput
        | Role::TimeInput => role::EDIT,
        Role::Slider | Role::SpinButton => role::SLIDER,
        Role::Image => role::IMAGE,
        Role::ProgressIndicator => role::PROGRESS,
        Role::Dialog | Role::AlertDialog => role::DIALOG,
        Role::ScrollView => role::LIST,
        _ => role::OTHER,
    }
}

impl Walk<'_> {
    fn has_modal(&self, id: NodeId, depth: usize) -> bool {
        let Some(node) = self.all.get(&id) else {
            return false;
        };
        !node.is_hidden()
            && (node.is_modal()
                || depth < MOST_DEPTH
                    && node
                        .children()
                        .iter()
                        .any(|c| self.has_modal(*c, depth + 1)))
    }

    fn id(&mut self, node: NodeId) -> i32 {
        *self.ids.entry(node).or_insert_with(|| {
            *self.next = self.next.wrapping_add(1) & i32::MAX;
            *self.next
        })
    }

    fn node(&mut self, id: NodeId, parent: i32, above: Affine, depth: usize) {
        if depth > MOST_DEPTH || self.out.len() >= MOST_NODES {
            return;
        }
        let Some(&node) = self.all.get(&id) else {
            return;
        };
        // A live region is spoken of, not explored.
        if node.is_hidden()
            || node.role() == Role::TextRun
            || matches!(node.live(), Some(Live::Polite | Live::Assertive))
        {
            return;
        }
        let transform = node.transform().map_or(above, |t| above * *t);
        let mut parent = parent;
        if let Some(view) = self.view(id, node, parent, transform) {
            parent = view.id;
            self.seen.insert(view.id, (id, view.bounds));
            self.out.push(view);
        }
        for child in node.children() {
            self.node(*child, parent, transform, depth + 1);
        }
    }

    /// The view of `node`, unless there is nothing in it to read or to press.
    fn view(&mut self, id: NodeId, node: &Node, parent: i32, transform: Affine) -> Option<VNode> {
        let role = role_of(node.role());
        let mut name = node.label().unwrap_or_default().to_owned();
        if name.is_empty() {
            let by = node.labelled_by().iter().filter_map(|l| self.all.get(l));
            let parts: Vec<&str> = by.filter_map(|l| l.value().or_else(|| l.label())).collect();
            name = parts.join(" ");
        }
        let mut text = String::new();
        if role == role::TEXT && name.is_empty() {
            node.value().unwrap_or_default().clone_into(&mut name);
        } else if role == role::EDIT {
            node.value().unwrap_or_default().clone_into(&mut text);
            if text.is_empty() {
                text = self.runs(node).concat();
            }
        } else if let Some(value) = node.value()
            && !value.is_empty()
            && value != name
        {
            name = join(&name, value);
        }
        // A tooltip often only repeats the name.
        if let Some(said) = node.description()
            && said != name
        {
            name = join(&name, said);
        }
        let password = node.role() == Role::PasswordInput;
        let clickable = node.supports_action(Action::Click) && role != role::TEXT;
        // Nameless and out of the keyboard's way: a backdrop or a scroll bar.
        let reached = clickable && node.supports_action(Action::Focus);
        let holds = matches!(role, role::EDIT | role::CHECKBOX | role::LIST);
        if name.is_empty() && !holds && !reached {
            return None;
        }
        let bounds = transform.transform_rect_bbox(node.bounds()?);
        let window = self.window.unwrap_or(bounds);
        let (left, top) = (bounds.x0.max(window.x0), bounds.y0.max(window.y0));
        let (right, bottom) = (bounds.x1.min(window.x1), bounds.y1.min(window.y1));
        // Scrolled out of the window: nothing to put a frame around.
        if right - left < 1.0 || bottom - top < 1.0 {
            return None;
        }
        let selection = if role == role::EDIT {
            self.selection(node)
        } else {
            [-1, -1]
        };
        let mut flags = 0;
        let mut set = |on: bool, bit: i32| {
            if on {
                flags |= bit;
            }
        };
        set(clickable, flag::CLICKABLE);
        set(node.supports_action(Action::Focus), flag::FOCUSABLE);
        set(node.toggled().is_some(), flag::CHECKABLE);
        set(node.toggled() == Some(Toggled::True), flag::CHECKED);
        set(node.is_selected() == Some(true), flag::SELECTED);
        set(node.is_disabled(), flag::DISABLED);
        set(password, flag::PASSWORD);
        set(node.role() == Role::Heading, flag::HEADING);
        set(node.role() == Role::MultilineTextInput, flag::MULTILINE);
        let text = if password {
            "\u{2022}".repeat(text.chars().count().min(MOST_CHARS))
        } else {
            clip(&text)
        };
        Some(VNode {
            id: self.id(id),
            parent,
            role,
            flags,
            // Rounded outwards is not needed: a pixel more or less is not felt.
            bounds: [left as i32, top as i32, right as i32, bottom as i32],
            selection,
            name: clip(&name),
            text,
            hint: clip(node.placeholder().unwrap_or_default()),
        })
    }

    /// The lines of a text field, from its text runs.
    fn runs(&self, field: &Node) -> Vec<&str> {
        let runs = field.children().iter().filter_map(|c| self.all.get(c));
        runs.filter(|n| n.role() == Role::TextRun)
            .filter_map(|n| n.value())
            .collect()
    }

    /// Where the field's selection is, in UTF-16 units.
    fn selection(&self, field: &Node) -> [i32; 2] {
        let Some(selection) = field.text_selection() else {
            return [-1, -1];
        };
        let at = |position: egui::accesskit::TextPosition| {
            let mut before = 0;
            for child in field.children() {
                let Some(run) = self.all.get(child) else {
                    continue;
                };
                if *child == position.node {
                    let lengths = run.character_lengths();
                    let upto = lengths.iter().take(position.character_index);
                    let bytes: usize = upto.map(|l| usize::from(*l)).sum();
                    let head = run.value().and_then(|v| v.get(..bytes)).unwrap_or_default();
                    return i32::try_from(before + head.encode_utf16().count()).unwrap_or(-1);
                }
                before += run.value().map_or(0, |v| v.encode_utf16().count());
            }
            -1
        };
        [at(selection.anchor), at(selection.focus)]
    }
}

fn join(name: &str, more: &str) -> String {
    if name.is_empty() {
        more.to_owned()
    } else {
        format!("{name}, {more}")
    }
}

#[cfg(test)]
mod tests;
