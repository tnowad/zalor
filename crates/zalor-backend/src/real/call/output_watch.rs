//! Which speaker or headset the call's sound comes out of, watched while a call runs: a private
//! output that goes away must not hand the call to a loudspeaker unasked. A sound server moves
//! a stream by itself without any error, so it is asked about once a second, on a thread of its
//! own.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use serde_json::Value;

/// How often the output is looked at.
const EVERY: Duration = Duration::from_secs(1);

/// What kind of output it is, as far as the system tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    /// Only the user hears it: headphones, a headset, Bluetooth.
    Private,
    /// Everyone around hears it.
    Speaker,
    Unknown,
}

/// The output the sound comes out of: the device and, where there is one, its port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub kind: OutputKind,
}

/// Looks up the current output; `None` when the system cannot say.
pub type OutputProbe = Box<dyn FnMut() -> Option<Output> + Send>;

/// Whether going from `from` to `to` takes the sound out of the user's ears, or may: then the
/// call falls silent and asks. From one loudspeaker to another, and to anything private, goes
/// through.
pub(super) fn left_private(from: &Output, to: &Output) -> bool {
    from.id != to.id && from.kind != OutputKind::Speaker && to.kind != OutputKind::Private
}

/// The kind told by the names a system gives a device and its port.
pub(super) fn kind_of(words: &str) -> OutputKind {
    let words = words.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|w| words.contains(w));
    if has(&[
        "headphone",
        "headset",
        "earbud",
        "earpiece",
        "airpod",
        "bluez",
        "bluetooth",
        "hands-free",
        "handsfree",
    ]) {
        OutputKind::Private
    } else if has(&["speaker", "hdmi", "displayport", "lineout", "line-out"]) {
        OutputKind::Speaker
    } else {
        OutputKind::Unknown
    }
}

/// The default sink and its active port, from `pactl get-default-sink` and `pactl list sinks`
/// (`PulseAudio`, and `PipeWire` serving its protocol).
fn parse_pactl(default: &str, sinks: &str) -> Option<Output> {
    let default = default.trim();
    let mut ours = false;
    let (mut port, mut about) = (String::new(), String::new());
    let mut found = false;
    for line in sinks.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Name: ") {
            ours = name == default;
            found |= ours;
        }
        if !ours {
            continue;
        }
        if let Some(p) = line.strip_prefix("Active Port: ") {
            p.clone_into(&mut port);
        } else if line.starts_with("device.form_factor") || line.starts_with("device.bus") {
            about.push_str(line);
        }
    }
    // The port says more than the device: a sound card has speakers and a jack.
    let by_port = kind_of(&port);
    let kind = if by_port == OutputKind::Unknown {
        kind_of(&format!("{default} {about}"))
    } else {
        by_port
    };
    found.then(|| Output {
        id: format!("{default}:{port}"),
        kind,
    })
}

/// The same from `pw-dump` (`PipeWire` without `pactl`).
fn parse_pw_dump(dump: &str) -> Option<Output> {
    let all: Value = serde_json::from_str(dump).ok()?;
    let all = all.as_array()?;
    let default = all
        .iter()
        .filter_map(|o| o.get("metadata")?.as_array())
        .flatten()
        .find(|m| m["key"] == "default.audio.sink")?["value"]["name"]
        .as_str()?;
    let node = all
        .iter()
        .map(|o| &o["info"]["props"])
        .find(|p| p["node.name"] == default)?;
    let route = all
        .iter()
        .find(|o| o["id"] == node["device.id"])
        .and_then(|d| d["info"]["params"]["Route"].as_array())
        .and_then(|routes| {
            routes
                .iter()
                .find(|r| r["direction"] == "Output" && r["device"] == node["card.profile.device"])
        })
        .and_then(|r| r["name"].as_str())
        .unwrap_or_default();
    let by_port = kind_of(route);
    let kind = if by_port == OutputKind::Unknown {
        let about = [&node["device.form-factor"], &node["device.bus"]]
            .map(|v| v.as_str().unwrap_or_default());
        kind_of(&format!("{default} {}", about.join(" ")))
    } else {
        by_port
    };
    Some(Output {
        id: format!("{default}:{route}"),
        kind,
    })
}

/// The probe of this system. Linux asks the sound server; plain ALSA cannot say.
#[cfg(all(feature = "call-audio", target_os = "linux"))]
#[expect(clippy::unnecessary_wraps, reason = "as AudioIo asks")]
pub(super) fn system_probe() -> Option<OutputProbe> {
    fn run(program: &str, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
    Some(Box::new(|| {
        if let Some(found) = picked_output() {
            return Some(found);
        }
        run("pactl", &["get-default-sink"])
            .and_then(|d| parse_pactl(&d, &run("pactl", &["list", "sinks"])?))
            .or_else(|| parse_pw_dump(&run("pw-dump", &[])?))
    }))
}

/// Windows and macOS: what the system calls the default output.
#[cfg(all(feature = "call-audio", not(target_os = "linux")))]
#[expect(clippy::unnecessary_wraps, reason = "as AudioIo asks")]
pub(super) fn system_probe() -> Option<OutputProbe> {
    Some(Box::new(|| {
        picked_output().or_else(|| {
            let (name, private) = zalor_audio::devices::default_output()?;
            let kind = if private {
                OutputKind::Private
            } else {
                kind_of(&name)
            };
            Some(Output { id: name, kind })
        })
    }))
}

/// The output picked in Settings, while it is there.
#[cfg(feature = "call-audio")]
fn picked_output() -> Option<Output> {
    let want = zalor_audio::devices::current().output?;
    zalor_audio::devices::output_devices()
        .contains(&want)
        .then(|| Output {
            kind: kind_of(&want),
            id: want,
        })
}

/// The thread that looks; it ends when this is dropped.
pub(super) struct OutputWatch {
    pub(super) seen: Receiver<Option<Output>>,
    /// Look now.
    pub(super) nudge: Sender<()>,
}

impl OutputWatch {
    pub(super) fn start(mut probe: OutputProbe) -> Self {
        let (tx, seen) = std::sync::mpsc::channel();
        let (nudge, nudged) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("zalor-output-watch".into())
            .spawn(move || {
                loop {
                    if tx.send(probe()).is_err()
                        || nudged.recv_timeout(EVERY) == Err(RecvTimeoutError::Disconnected)
                    {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("call audio: cannot watch the output: {e}");
        }
        Self { seen, nudge }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(id: &str, kind: OutputKind) -> Output {
        Output {
            id: id.into(),
            kind,
        }
    }

    #[test]
    fn only_leaving_the_ears_holds_the_sound() {
        use OutputKind::{Private, Speaker, Unknown};
        let cases = [
            (Private, Speaker, true),
            (Private, Unknown, true),
            (Private, Private, false),
            (Speaker, Speaker, false),
            (Speaker, Unknown, false),
            (Speaker, Private, false),
            (Unknown, Speaker, true),
            (Unknown, Unknown, true),
        ];
        for (from, to, held) in cases {
            assert_eq!(
                left_private(&out("a", from), &out("b", to)),
                held,
                "{from:?} {to:?}"
            );
        }
        assert!(!left_private(&out("a", Private), &out("a", Private)));
    }

    const SINKS: &str = "Sink #1\n\tName: alsa_output.pci.analog-stereo\n\tProperties:\n\
        \t\tdevice.bus = \"pci\"\n\t\tdevice.form_factor = \"internal\"\n\
        \tActive Port: PORT\nSink #2\n\tName: bluez_output.11_22\n\tActive Port: headset-output\n";

    #[test]
    fn a_pulled_jack_is_seen_in_the_active_port() {
        let at = |port: &str| {
            parse_pactl(
                "alsa_output.pci.analog-stereo\n",
                &SINKS.replace("PORT", port),
            )
            .unwrap()
        };
        let jack = at("analog-output-headphones");
        let speakers = at("analog-output-speaker");
        assert_eq!(jack.kind, OutputKind::Private);
        assert_eq!(speakers.kind, OutputKind::Speaker);
        assert!(left_private(&jack, &speakers));
        let bt = parse_pactl("bluez_output.11_22", SINKS).unwrap();
        assert_eq!(bt.kind, OutputKind::Private);
        assert_eq!(parse_pactl("gone", SINKS), None);
    }

    #[test]
    fn pipewire_tells_the_route_of_the_default_sink() {
        let dump = |route: &str| {
            serde_json::json!([
                {"id": 30, "metadata": [{"key": "default.audio.sink", "value": {"name": "alsa_output.x"}}]},
                {"id": 40, "info": {"params": {"Route": [
                    {"direction": "Input", "device": 1, "name": "analog-input-mic"},
                    {"direction": "Output", "device": 1, "name": route}]}}},
                {"id": 50, "info": {"props": {
                    "node.name": "alsa_output.x", "device.id": 40, "card.profile.device": 1}}},
            ])
            .to_string()
        };
        let jack = parse_pw_dump(&dump("analog-output-headphones")).unwrap();
        let speakers = parse_pw_dump(&dump("analog-output-speaker")).unwrap();
        assert_eq!(jack.kind, OutputKind::Private);
        assert!(left_private(&jack, &speakers));
        assert_eq!(parse_pw_dump("[]"), None);
        assert_eq!(parse_pw_dump("not json"), None);
    }
}
