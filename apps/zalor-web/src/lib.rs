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
    CommandSink, LaunchOptions, ModelOptions, SharedModel, Waker, WebBack, event_channel,
    launch_web,
};

#[wasm_bindgen]
extern "C" {
    /// The page's (index.html) record of how many levels the app can go back.
    #[wasm_bindgen(js_name = zalorBackDepth, catch)]
    fn back_depth(depth: u32) -> Result<(), JsValue>;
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
