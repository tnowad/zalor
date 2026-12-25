//! The accessibility tree for the web build (docs/web.md, "Accessibility"). eframe's web runner
//! drops egui's `AccessKit` tree, so it is taken from egui here, written as JSON for the page's
//! `a11y.js` to mirror into the DOM, and the page's requests are turned back into egui's events.

use egui::accesskit::{
    Action, ActionData, ActionRequest, Live, Node, NodeId, Role, Toggled, TreeId, TreeUpdate,
};
use serde_json::{Map, Value, json};

/// The longest text of one node sent to the page, in characters.
const MAX_TEXT: usize = 2000;

/// The actions the page may ask for, by the name it uses.
const ACTIONS: [(&str, Action); 7] = [
    ("click", Action::Click),
    ("focus", Action::Focus),
    ("increment", Action::Increment),
    ("decrement", Action::Decrement),
    ("expand", Action::Expand),
    ("collapse", Action::Collapse),
    ("setValue", Action::SetValue),
];

/// `s` for a screen reader: without the icon font's glyphs (Private Use Area), which it would
/// spell out as nonsense.
fn text(s: &str) -> String {
    let icon = |c: char| ('\u{e000}'..='\u{f8ff}').contains(&c);
    let kept: String = s.chars().filter(|c| !icon(*c)).take(MAX_TEXT).collect();
    kept.trim().to_owned()
}

fn node_json(id: NodeId, node: &Node, scale: f64) -> Value {
    let mut out = Map::new();
    // Ids are u64 and do not fit a JavaScript number.
    out.insert("id".into(), json!(id.0.to_string()));
    out.insert("role".into(), json!(format!("{:?}", node.role())));
    let secret = node.role() == Role::PasswordInput;
    let label = node.label().filter(|s| !s.is_empty());
    let value = node.value().filter(|s| !s.is_empty() && !secret);
    if let Some(label) = label {
        out.insert("label".into(), json!(text(label)));
    }
    if let Some(value) = value {
        out.insert("value".into(), json!(text(value)));
    }
    // A text field with no label of its own is named by its hint.
    if let Some(placeholder) = node.placeholder().filter(|s| !s.is_empty()) {
        out.insert("placeholder".into(), json!(text(placeholder)));
    }
    if let Some(description) = node.description().or_else(|| node.tooltip()) {
        out.insert("description".into(), json!(text(description)));
    }
    if let Some(number) = node.numeric_value() {
        out.insert("number".into(), json!(number));
        out.insert("min".into(), json!(node.min_numeric_value()));
        out.insert("max".into(), json!(node.max_numeric_value()));
    }
    if let Some(toggled) = node.toggled() {
        let toggled = match toggled {
            Toggled::True => "true",
            Toggled::False => "false",
            Toggled::Mixed => "mixed",
        };
        out.insert("checked".into(), json!(toggled));
    }
    if let Some(selected) = node.is_selected() {
        out.insert("selected".into(), json!(selected));
    }
    if let Some(expanded) = node.is_expanded() {
        out.insert("expanded".into(), json!(expanded));
    }
    if node.is_disabled() {
        out.insert("disabled".into(), json!(true));
    }
    if node.is_modal() {
        out.insert("modal".into(), json!(true));
    }
    match node.live() {
        Some(Live::Polite) => {
            out.insert("live".into(), json!("polite"));
        }
        Some(Live::Assertive) => {
            out.insert("live".into(), json!("assertive"));
        }
        _ => {}
    }
    if let Some(b) = node.bounds() {
        let px = |v: f64| (v * scale).round();
        out.insert(
            "bounds".into(),
            json!([px(b.x0), px(b.y0), px(b.width()), px(b.height())]),
        );
    }
    let actions: Vec<&str> = ACTIONS
        .iter()
        .filter(|(_, a)| node.supports_action(*a))
        .map(|(name, _)| *name)
        .collect();
    if !actions.is_empty() {
        out.insert("actions".into(), json!(actions));
    }
    let children: Vec<String> = node.children().iter().map(|c| c.0.to_string()).collect();
    if !children.is_empty() {
        out.insert("children".into(), json!(children));
    }
    Value::Object(out)
}

/// The whole tree as `{root, focus, lang, nodes}`; `scale` takes egui's points to CSS pixels.
pub(crate) fn tree_json(update: &TreeUpdate, scale: f32, lang: &str) -> String {
    let root = update.tree.as_ref().map(|t| t.root.0.to_string());
    let nodes: Vec<Value> = update
        .nodes
        .iter()
        .map(|(id, node)| node_json(*id, node, f64::from(scale)))
        .collect();
    json!({
        "root": root,
        "focus": update.focus.0.to_string(),
        "lang": lang,
        "nodes": nodes,
    })
    .to_string()
}

/// The page's request as egui's event, or `None` when it is not one of ours.
pub(crate) fn action(node: &str, name: &str, value: Option<&str>) -> Option<egui::Event> {
    let target_node = NodeId(node.parse().ok()?);
    let action = ACTIONS.iter().find(|(n, _)| *n == name)?.1;
    let data = match action {
        Action::SetValue => Some(ActionData::Value(
            value?.chars().take(MAX_TEXT).collect::<String>().into(),
        )),
        _ => None,
    };
    Some(egui::Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node,
        data,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(
        ctx: &egui::Context,
        input: egui::RawInput,
        mut ui: impl FnMut(&mut egui::Ui),
    ) -> Value {
        let out = ctx.run_ui(input, |u| ui(u));
        let mut out = out;
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("enabled");
        serde_json::from_str(&tree_json(&update, 2.0, "vi")).unwrap()
    }

    fn named<'a>(tree: &'a Value, label: &str) -> &'a Value {
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["label"] == label || n["value"] == label)
            .unwrap_or_else(|| panic!("no node {label}: {tree}"))
    }

    #[test]
    fn a_button_is_mirrored_and_its_click_comes_back() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut clicks = 0;
        let mut draw = |ui: &mut egui::Ui| {
            if ui.button("Send").clicked() {
                clicks += 1;
            }
        };
        tree(&ctx, egui::RawInput::default(), &mut draw);
        let seen = tree(&ctx, egui::RawInput::default(), &mut draw);
        let button = named(&seen, "Send");
        assert_eq!(button["role"], "Button");
        assert_eq!(seen["lang"], "vi");
        assert!(button["bounds"][2].as_f64().unwrap() > 0.0);
        let id = button["id"].as_str().unwrap();
        let mut input = egui::RawInput::default();
        input.events.push(action(id, "click", None).unwrap());
        tree(&ctx, input, &mut draw);
        assert_eq!(clicks, 1);
    }

    #[test]
    fn a_password_is_never_written_out() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut secret = "hunter2".to_owned();
        let mut draw = |ui: &mut egui::Ui| {
            ui.add(egui::TextEdit::singleline(&mut secret).password(true));
        };
        tree(&ctx, egui::RawInput::default(), &mut draw);
        let seen = tree(&ctx, egui::RawInput::default(), &mut draw);
        assert!(!seen.to_string().contains("hunter2"), "{seen}");
    }

    #[test]
    fn icon_glyphs_are_not_spelled_out() {
        assert_eq!(text("\u{e42a} Log out"), "Log out");
        assert_eq!(text("Tiếng Việt 👋"), "Tiếng Việt 👋");
    }

    #[test]
    fn what_the_page_makes_up_is_ignored() {
        assert!(action("x", "click", None).is_none());
        assert!(action("1", "delete everything", None).is_none());
        assert!(action("1", "setValue", None).is_none());
        assert!(action("18446744073709551615", "focus", None).is_some());
    }
}
