//! The group, contact and conversation-details screens at phone, tablet and desktop sizes under
//! a finger: nothing runs off the window, and every button is a finger target tall.

use std::collections::HashSet;
use std::sync::mpsc;

use egui::accesskit::{NodeId, Role};
use egui::{Context, Event, Pos2, Rect, Vec2, vec2};
use zalor_model::{
    Account, ClientEvent, Command, ConvId, Conversation, ConversationKind, GroupMembers, Profile,
    UserId,
};

use crate::group_admin::{GroupAdminUi, Request, StorageTab};
use crate::group_tools::{GroupToolsUi, ToolDialog, ToolKind};
use crate::i18n::t;
use crate::icons;
use crate::input_mode::{self, InputMode};
use crate::model::{ModelOptions, SharedModel};
use crate::perf_tests::Bench;
use crate::tokens::size;

const SIZES: [Vec2; 6] = [
    vec2(2560.0, 1440.0),
    vec2(320.0, 568.0),
    vec2(360.0, 800.0),
    vec2(800.0, 360.0),
    vec2(768.0, 1024.0),
    vec2(1280.0, 800.0),
];

fn model() -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, commands) = mpsc::channel();
    let model = SharedModel::new(
        Box::new(tx),
        &ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        },
    );
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let ids = ["me", "lan", "minh"];
        let profiles: Vec<Profile> = ids
            .iter()
            .map(|id| Profile {
                user_id: UserId::new(*id),
                display_name: format!("Nguyễn Thị Phương Thảo Rất Dài {id}"),
                avatar_url: None,
            })
            .collect();
        core.apply(ClientEvent::ProfilesLoaded(profiles.clone()));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 3 },
                "Nhóm gia đình và những người bạn thân thiết từ thời đại học",
            ),
            Conversation::new(
                ConvId::new("u:lan"),
                ConversationKind::Direct {
                    peer: UserId::new("lan"),
                },
                "Lan",
            ),
        ]));
        core.apply(ClientEvent::GroupMembersLoaded {
            conv: ConvId::new("g:1"),
            members: GroupMembers {
                members: ids.iter().map(|i| UserId::new(*i)).collect(),
                admins: Vec::new(),
                owner: Some(UserId::new("me")),
            },
            profiles,
        });
    }
    (model, commands)
}

/// The painted texts that run off the window's sides.
fn outside(output: &egui::FullOutput, size: Vec2) -> Vec<String> {
    fn walk(shape: &egui::Shape, clip: Rect, width: f32, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if rect.intersects(clip) && (rect.min.x < -0.5 || rect.max.x > width + 0.5) {
                    out.push(t.galley.text().to_owned());
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, width, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, s.clip_rect, size.x, &mut out);
    }
    // A field scrolls its own text.
    let update = output.platform_output.accesskit_update.as_ref();
    let values: Vec<&str> = update
        .into_iter()
        .flat_map(|u| &u.nodes)
        .filter_map(|(_, node)| node.value())
        .collect();
    out.retain(|t| !values.contains(&t.as_str()));
    out
}

/// Every painted text is inside the window from side to side, but for what ran off it
/// `before` the screen under test was opened.
#[track_caller]
fn assert_inside(output: &egui::FullOutput, before: &[String], size: Vec2, what: &str) {
    let mut out = outside(output, size);
    out.retain(|t| !before.contains(t));
    let faint = crate::painted_checks::faint(&output.shapes);
    assert!(faint.is_empty(), "{what} at {size:?}: {faint:#?}");
    assert!(
        out.is_empty(),
        "{what} at {size:?}: off the window: {out:?}"
    );
}

/// The buttons of the frame's accessibility tree: id, name and bounds.
fn buttons(output: &egui::FullOutput) -> Vec<(NodeId, String, Rect)> {
    let update = output.platform_output.accesskit_update.as_ref().unwrap();
    update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button)
        .filter_map(|(id, node)| {
            let b = node.bounds()?;
            let rect = Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            );
            let name = node.label().unwrap_or_default().to_owned();
            Some((*id, name, rect))
        })
        .collect()
}

/// Every button that was not there `before` is a finger target tall.
#[track_caller]
fn assert_targets(output: &egui::FullOutput, before: &HashSet<NodeId>, size: Vec2, what: &str) {
    let small: Vec<(String, Vec2)> = buttons(output)
        .into_iter()
        .filter(|(id, _, rect)| !before.contains(id) && rect.height() < size::TOUCH_TARGET - 0.5)
        .map(|(_, name, rect)| (name, rect.size()))
        .collect();
    assert!(small.is_empty(), "{what} at {size:?}: too small: {small:?}");
}

/// Runs `draw` alone in a window of `size` under a finger, until it has settled.
fn alone(size: Vec2, mut draw: impl FnMut(&Context)) -> egui::FullOutput {
    let ctx = Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    input_mode::set(&ctx, InputMode::Touch);
    let mut last = None;
    for frame in 0..6 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(f64::from(frame) / 30.0),
            ..Default::default()
        };
        crate::components::main_actions::clear();
        let mut output = ctx.run_ui(input, |ui| draw(ui.ctx()));
        output.textures_delta.clear();
        last = Some(output);
    }
    let window = Rect::from_min_size(Pos2::ZERO, size);
    let below = crate::responsive_tests::BELOW_THE_FOLD;
    let hidden = crate::components::main_actions::out_of_view(window, below);
    assert!(hidden.is_empty(), "{size:?}: below the fold {hidden:?}");
    last.unwrap()
}

#[test]
fn group_dialogs_fit_every_screen() {
    let conv = ConvId::new("g:1");
    let requests = [
        ("members", Request::Members(conv.clone())),
        ("requests", Request::Requests(conv.clone())),
        ("settings", Request::Settings(conv.clone())),
        ("link", Request::Link(conv.clone())),
        ("join", Request::JoinLink(None)),
        ("leave", Request::Leave(conv.clone())),
        ("disband", Request::Disband(conv.clone())),
        ("storage", Request::Storage(conv.clone(), StorageTab::Files)),
    ];
    for size in SIZES {
        for (name, request) in &requests {
            let (model, _commands) = model();
            let mut dialogs = GroupAdminUi::default();
            dialogs.open(&mut model.lock(), request.clone());
            let output = alone(size, |ctx| dialogs.show(ctx, &mut model.lock()));
            assert_inside(&output, &[], size, name);
            assert_targets(&output, &HashSet::new(), size, name);
        }
    }
}

#[test]
fn tool_dialogs_fit_every_screen() {
    let conv = ConvId::new("g:1");
    for size in SIZES {
        for kind in [ToolKind::Poll, ToolKind::Reminder, ToolKind::Note] {
            let (model, _commands) = model();
            let mut tools = GroupToolsUi::default();
            assert!(tools.open(&model.lock(), kind, &conv));
            // The poll form with its settings too: beside the question, or under it.
            if let Some(ToolDialog::CreatePoll { form, .. }) = tools.dialog_mut() {
                form.settings_open = true;
            }
            let output = alone(size, |ctx| tools.show(ctx, &mut model.lock()));
            let what = format!("{kind:?}");
            assert_inside(&output, &[], size, &what);
            assert_targets(&output, &HashSet::new(), size, &what);
        }
    }
}

#[test]
fn export_dialog_fits_every_screen() {
    for size in SIZES {
        for (name, chat) in [("choice", None), ("one chat", Some(ConvId::new("g:1")))] {
            let (model, _commands) = model();
            let mut export = crate::export_ui::ExportUi::default();
            export.open(chat);
            let prefs = zalor_model::storage::FilePrefs::default();
            let output = alone(size, |ctx| export.show(ctx, &mut model.lock(), &prefs));
            assert_inside(&output, &[], size, name);
            assert_targets(&output, &HashSet::new(), size, name);
            let title = t("export.title");
            assert!(
                output.shapes.iter().any(|s| painted(&s.shape, title)),
                "{name} at {size:?}: not open"
            );
        }
    }
}

fn painted(shape: &egui::Shape, text: &str) -> bool {
    match shape {
        egui::Shape::Text(t) => t.galley.text() == text,
        egui::Shape::Vec(v) => v.iter().any(|s| painted(s, text)),
        _ => false,
    }
}

fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("at least one frame")
}

fn app(size: Vec2) -> (Bench, mpsc::Receiver<Command>) {
    let (model, commands) = model();
    let mut bench = Bench::new(model, size);
    bench.ctx.enable_accesskit();
    input_mode::set(&bench.ctx, InputMode::Touch);
    frames(&mut bench, 3);
    (bench, commands)
}

/// Lays the screen out for the mouse, which the test's clicks are: pressing while it is still
/// laid out for a finger would move things from under the pointer.
fn for_mouse(bench: &mut Bench) -> egui::FullOutput {
    input_mode::set(&bench.ctx, InputMode::Mouse);
    frames(bench, 2)
}

/// Clicks `pos`; returns the output once what it opened has settled.
fn click_at(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![Event::PointerMoved(pos), button(true)]);
    bench.run(vec![button(false)]);
    // Go on as a finger.
    frames(bench, 1);
    input_mode::set(&bench.ctx, InputMode::Touch);
    frames(bench, 4)
}

/// Clicks the last button named `name`, or else the last painted text equal to it.
#[track_caller]
fn click(bench: &mut Bench, name: &str) -> egui::FullOutput {
    fn text(shape: &egui::Shape, want: &str, out: &mut Option<Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                *out = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| text(s, want, out)),
            _ => {}
        }
    }
    let output = for_mouse(bench);
    let mut at = buttons(&output)
        .into_iter()
        .rfind(|(_, label, _)| label == name)
        .map(|(_, _, rect)| rect.center());
    if at.is_none() {
        for s in &output.shapes {
            text(&s.shape, name, &mut at);
        }
    }
    let at = at.unwrap_or_else(|| panic!("no {name:?}: {:?}", buttons(&output)));
    click_at(bench, at)
}

/// The header's details toggle, which a narrow header keeps in its "More" menu.
#[track_caller]
fn open_details(bench: &mut Bench) -> egui::FullOutput {
    let output = for_mouse(bench);
    // The header's, not the rail's toggle of the chat list, which has the same glyph.
    if let Some(at) = first_text(&output, icons::SIDEBAR_SIMPLE).filter(|at| at.y < 70.0) {
        return click_at(bench, at);
    }
    let more = buttons(&output)
        .into_iter()
        .find(|(_, label, rect)| label == t("common.more") && rect.max.y < 70.0)
        .expect("the header's More button")
        .2;
    click_at(bench, more.center());
    let entry = format!("{}  {}", icons::SIDEBAR_SIMPLE, t("conv.show_info"));
    click(bench, &entry)
}

/// The centre of the first painted text equal to `want`.
fn first_text(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    fn walk(shape: &egui::Shape, want: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
            _ => None,
        }
    }
    output.shapes.iter().find_map(|s| walk(&s.shape, want))
}

fn ids(output: &egui::FullOutput) -> HashSet<NodeId> {
    buttons(output).into_iter().map(|b| b.0).collect()
}

#[test]
fn contact_pages_fit_every_screen() {
    for size in SIZES {
        let (mut bench, _commands) = app(size);
        // The rail's or the bottom bar's icon, not one that the page beside it paints.
        let output = for_mouse(&mut bench);
        let at = first_text(&output, icons::ADDRESS_BOOK).expect("navigation");
        click_at(&mut bench, at);
        let output = frames(&mut bench, 3);
        assert_eq!(
            bench.app.section(),
            crate::rail::Section::Contacts,
            "{size:?}"
        );
        // The switcher's line scrolls sideways: its last names start off the window.
        let strip = if size.x < 720.0 {
            crate::contacts::ContactsTab::ALL
                .map(|t| t.label().to_owned())
                .to_vec()
        } else {
            Vec::new()
        };
        assert_inside(&output, &strip, size, "friends");
    }
}

#[test]
fn details_fit_every_screen_and_reach_add_members() {
    for size in SIZES {
        let (mut bench, _commands) = app(size);
        {
            let mut core = bench.app.model().lock();
            let commands = core.state_mut().open_conversation(&ConvId::new("g:1"));
            core.dispatch_all(commands);
        }
        let mut output = frames(&mut bench, 3);
        // The conversation itself is not under test here.
        let chat = outside(&output, size);
        // Docked from 1180 wide; a toggle in the conversation's header below that.
        if size.x < 1180.0 {
            let before = ids(&output);
            output = open_details(&mut bench);
            assert_targets(&output, &before, size, "details");
        }
        assert_inside(&output, &chat, size, "details");
        // A short window scrolls to the quick actions; these all show them.
        let before = ids(&output);
        let output = click(&mut bench, "Add members");
        assert_inside(&output, &chat, size, "add members");
        assert_targets(&output, &before, size, "add members");
        // Its footer answers, so the dialog is above the details.
        assert!(buttons(&output).iter().any(|b| b.1 == "Add"), "{size:?}");
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        bench.run(vec![escape]);
        let output = frames(&mut bench, 3);
        assert!(
            !buttons(&output).iter().any(|b| b.1 == "Add"),
            "{size:?}: the dialog is still there"
        );
    }
}
