//! zalor web demo: the full egui app running on the scripted fake backend, with no account and no
//! network. The crate is wasm-only; on other targets it is empty so the workspace still checks.
//!
//! There are no OS threads on `wasm32-unknown-unknown`, so the two background "threads" of the
//! desktop app become:
//! - the fake backend runs as a future on the browser's event loop (`wasm_bindgen_futures::spawn_local`),
//! - the model is pumped on the UI thread inside `zalor_ui::launch_web`'s per-frame `logic` hook.
#![cfg(target_arch = "wasm32")]

use std::cell::OnceCell;
use wasm_bindgen::prelude::*;
use zalor_fake::{Backend, FakeBackend, FakeScript};
use zalor_model::Command;
use zalor_ui::{
    CommandSink, FromPage, LaunchOptions, ModelOptions, SharedModel, SystemAppearance, ToPage,
    Waker, WebBack, event_channel, launch_web, on_page, send,
};

#[wasm_bindgen]
extern "C" {
    /// The page's (index.html) record of how many levels the app can go back.
    #[wasm_bindgen(js_name = zalorBackDepth, catch)]
    fn back_depth(depth: u32) -> Result<(), JsValue>;

    /// What else the app tells the page (web/page.js).
    #[wasm_bindgen(js_name = zalorPage, catch)]
    fn page(kind: &str, payload: &str) -> Result<(), JsValue>;
}

thread_local! {
    static BACK: OnceCell<WebBack> = const { OnceCell::new() };
}

/// The page calls this for each level the browser's Back went up.
#[wasm_bindgen]
pub fn zalor_back() {
    BACK.with(|back| {
        if let Some(back) = back.get() {
            back.request();
        }
    });
}

// The rest of what the page sends; see `zalor_ui::FromPage`.

#[wasm_bindgen]
pub fn zalor_emoji(packed: Vec<u8>) {
    send(FromPage::EmojiFont(packed));
}

#[wasm_bindgen]
pub fn zalor_appearance(more_contrast: bool, less_motion: bool) {
    send(FromPage::Appearance(SystemAppearance {
        // The colour scheme is eframe's own.
        dark: None,
        accent: None,
        high_contrast: Some(more_contrast),
        reduced_motion: Some(less_motion),
    }));
}

#[wasm_bindgen]
pub fn zalor_language(code: String) {
    send(FromPage::Language(code));
}

#[wasm_bindgen]
pub fn zalor_picture(bytes: Vec<u8>) {
    send(FromPage::Picture(bytes));
}

#[wasm_bindgen]
pub fn zalor_share(text: String) {
    send(FromPage::Share(text));
}

#[wasm_bindgen]
pub fn zalor_action(node: String, action: String, value: Option<String>) {
    send(FromPage::Action {
        node,
        action,
        value,
    });
}

fn tell_page(message: ToPage<'_>) {
    let result = match message {
        ToPage::Tree(json) => page("tree", json),
        ToPage::Badge(unread) => page("badge", &unread.to_string()),
        ToPage::Pictures { held, refused } => page("pictures", &format!("{held},{refused}")),
        ToPage::SignedOut => page("signedOut", ""),
    };
    if let Err(e) = result {
        log::warn!("the page did not take a message: {e:?}");
    }
}

/// Forwards UI commands to the fake backend over an unbounded tokio channel (which is
/// runtime-independent, so it works on wasm without a tokio runtime).
struct CmdSink(tokio::sync::mpsc::UnboundedSender<Command>);

impl CommandSink for CmdSink {
    fn send(&self, command: Command) -> bool {
        self.0.send(command).is_ok()
    }
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    console_log::init_with_level(log::Level::Info).ok();
    log::info!("zalor web demo starting");

    // Client -> model events (std mpsc; polled each frame by the UI via launch_web).
    let (mut events, events_rx) = event_channel();
    // UI/model -> client commands (unbounded tokio channel).
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();

    // The UI must be woken when an event arrives: unlike the desktop's ModelThread, the web pumps
    // the model inside the frame loop, so nothing would repaint an idle window otherwise.
    let waker = Waker::new();
    events.wake_on_send(waker.clone());

    // The scripted fake backend, driven by the browser's event loop.
    let backend = FakeBackend::new(FakeScript::default());
    wasm_bindgen_futures::spawn_local(backend.run(cmd_rx, events));

    // ModelOptions::default() sets auto_start_login, so the demo asks for a QR code right away.
    let model = SharedModel::new(Box::new(CmdSink(cmd_tx)), &ModelOptions::default());
    let options = LaunchOptions {
        app_id: "zalor-web".into(),
        title: "zalor".into(),
        ..LaunchOptions::default()
    };

    let back = WebBack::new(|depth| {
        if let Err(e) = back_depth(depth) {
            log::warn!("the page does not follow Back: {e:?}");
        }
    });
    BACK.with(|slot| slot.set(back.clone()).ok());
    on_page(tell_page);

    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = launch_web(
            &options,
            &waker,
            model,
            events_rx,
            "zalor",
            eframe::WebOptions::default(),
            back,
        )
        .await
        {
            log::error!("web UI stopped with an error: {e:?}");
        }
    });

    Ok(())
}
