//! Two made-up devices of one account over the loopback address, and another side that is not
//! to be trusted.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use zalo_client::testing::TempDir;
use zalor_model::{
    Account, ClientEvent, ConvId, HistoryOp, IncomingMessage, ListEvent, MessageBody, MsgId,
    Reactions, Timestamp, UserId,
};
use zalor_ui::ModelOptions;
use zalor_ui::move_api::What;

use super::channel::{Channel, commitment, key};
use super::code::{self, Code};
use super::payload::{Item, Kind, Manifest};
use super::wire::{self, Answer, Ask, MANIFEST, Reply, VERSION};
use super::*;

/// One device: its data folder and the running app's model.
struct Device {
    dir: TempDir,
    transfer: Transfer,
    /// What the app was asked to do.
    commands: Receiver<Command>,
}

fn device(uid: &str) -> Device {
    let device = device_before_hidden(uid);
    let mut core = device.transfer.model.lock();
    core.state_mut()
        .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    drop(core);
    device
}

/// A device that does not know yet which chats are hidden.
fn device_before_hidden(uid: &str) -> Device {
    let dir = TempDir::new("zalor-move");
    let (sink, commands) = std::sync::mpsc::channel();
    let model = SharedModel::new(Box::new(sink), &ModelOptions::default());
    {
        let mut core = model.lock();
        let state = core.state_mut();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(uid),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::WritingLoaded(Box::default()));
    }
    let mut transfer = Transfer::new(model, Waker::default(), dir.path().to_path_buf());
    transfer.loopback = true;
    transfer.limits.handshake = Duration::from_secs(2);
    Device {
        dir,
        transfer,
        commands,
    }
}

impl Device {
    fn hide(&self, conv: &str) {
        let mut core = self.transfer.model.lock();
        core.state_mut()
            .apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
                conv,
            )])));
    }

    fn history(&self, conv: &str, id: &str, text: &str) {
        let history = crate::cache::history::History::open(self.dir.path(), "42").unwrap();
        let message = IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new("7"),
            ts: Timestamp(1_000),
            body: MessageBody::Text(text.to_owned()),
            reactions: Reactions::default(),
        };
        let put = HistoryOp::Put {
            conv: ConvId::new(conv),
            message: Box::new(message),
            ttl: 0,
            plain: false,
        };
        history.apply(&[put]).unwrap();
    }

    fn texts(&self, conv: &str) -> Vec<String> {
        let history = crate::cache::history::History::open(self.dir.path(), "42").unwrap();
        history
            .page(&ConvId::new(conv), None, 100, 0)
            .unwrap()
            .messages
            .iter()
            .map(|m| m.body.preview_text())
            .collect()
    }

    fn download(&self, url: &str, name: &str, bytes: &[u8]) {
        let dir = crate::real::download_index::downloads_dir(self.dir.path(), "42").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        crate::real::download_index::update(self.dir.path(), "42", |index| {
            index.record(url, &path, bytes.len() as u64, true, 1);
        });
    }

    fn downloaded(&self, url: &str) -> Option<Vec<u8>> {
        let index = crate::real::download_index::load(self.dir.path(), "42");
        std::fs::read(index.lookup(url, 2)?).ok()
    }

    fn send(&self) -> Box<dyn Session> {
        self.transfer.send(SendOptions::default())
    }

    /// Nothing of a move is left to merge.
    fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(self.dir.path().join(DIR)).map_or(true, |mut d| d.next().is_none())
    }
}

fn wait(session: &dyn Session, what: &str, want: impl Fn(&Stage) -> bool) -> Stage {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let stage = session.stage();
        if want(&stage) {
            return stage;
        }
        assert!(Instant::now() < until, "waiting for {what}, at {stage:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn shown_code(session: &dyn Session) -> String {
    match wait(session, "the code", |s| matches!(s, Stage::Waiting { .. })) {
        Stage::Waiting { code, .. } => code,
        _ => unreachable!(),
    }
}

/// The same code, leading to `address`.
fn through(code: &str, address: SocketAddr) -> String {
    let mut code = code::parse(code).unwrap();
    code.address = address;
    code.text().unwrap()
}

fn confirm_both(sender: &dyn Session, receiver: &dyn Session) {
    let number = |s: &Stage| match s {
        Stage::Confirm { number, .. } | Stage::Compare { number } => Some(number.clone()),
        _ => None,
    };
    let theirs = wait(sender, "the number", |s| number(s).is_some());
    let mine = wait(receiver, "the number", |s| number(s).is_some());
    assert_eq!(number(&theirs), number(&mine));
    sender.confirm(true);
}

fn received(receiver: &dyn Session) {
    wait(receiver, "everything", |s| {
        matches!(s, Stage::Received { .. })
    });
}

fn done(session: &dyn Session) {
    wait(session, "the end", |s| matches!(s, Stage::Done { .. }));
}

fn failed(session: &dyn Session) -> Failure {
    match wait(session, "a failure", |s| matches!(s, Stage::Failed(_))) {
        Stage::Failed(f) => f,
        _ => unreachable!(),
    }
}

/// Passes connections on to `to`. The first one's answers are changed by `spoil` (position of
/// the byte, byte; `None` cuts). What the connecting side first sent is kept.
struct Proxy {
    address: SocketAddr,
    connections: Arc<AtomicUsize>,
    recorded: Arc<Mutex<Vec<u8>>>,
}

fn proxy(to: SocketAddr, spoil: impl Fn(usize, u8) -> Option<u8> + Send + Sync + 'static) -> Proxy {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let (count, record, spoil) = (connections.clone(), recorded.clone(), Arc::new(spoil));
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let first = count.fetch_add(1, Ordering::SeqCst) == 0;
            let Ok(server) = TcpStream::connect(to) else {
                continue;
            };
            let (mut from, mut into) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            let record = record.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    if first {
                        record.lock().unwrap().extend_from_slice(&buf[..n]);
                    }
                    if into.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = into.shutdown(std::net::Shutdown::Both);
            });
            let (mut from, mut into, spoil) = (server, client, spoil.clone());
            std::thread::spawn(move || {
                let mut at = 0;
                let mut buf = [0; 4096];
                'all: while let Ok(n @ 1..) = from.read(&mut buf) {
                    if first {
                        for byte in &mut buf[..n] {
                            let Some(changed) = spoil(at, *byte) else {
                                break 'all;
                            };
                            *byte = changed;
                            at += 1;
                        }
                    }
                    if into.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = into.shutdown(std::net::Shutdown::Both);
                let _ = from.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    Proxy {
        address,
        connections,
        recorded,
    }
}

/// A sending device with something of each kind.
fn full_device() -> Device {
    let a = device("42");
    a.history("u:7", "1", "hello from the computer");
    a.history("u:8", "2", "a hidden word");
    // The message the downloaded file came with.
    a.history("u:7", "4", "https://f/kept");
    a.hide("u:8");
    a.download("https://f/kept", "report.pdf", &vec![7; 3 * 1024 * 1024]);
    {
        let mut core = a.transfer.model.lock();
        core.state_mut()
            .organize(|o| o.set_note(&UserId::new("7"), "likes tea"));
    }
    std::fs::create_dir_all(a.dir.path().join("drafts")).unwrap();
    let draft = |text: &str| zalor_model::StoredDraft {
        older: None,
        text: zalor_model::RichText::plain(text),
        quote: None,
        time: Timestamp(5),
        images: Vec::new(),
    };
    let drafts = std::collections::BTreeMap::from([("u:7", draft("half written"))]);
    let drafts = serde_json::to_vec(&drafts).unwrap();
    std::fs::write(a.dir.path().join("drafts/42.json"), drafts).unwrap();
    std::fs::create_dir_all(a.dir.path().join("writing")).unwrap();
    let planned = |id: u64, conv: &str, text: &str| {
        serde_json::json!({"id": id, "conv": conv, "account": "42", "at": 1,
            "text": zalor_model::RichText::plain(text), "quote": null,
            "encrypted": false, "ttl": 0, "state": "Waiting"})
    };
    let writing = serde_json::json!({"next_id": 3,
        "quick": [{"id": 1, "keyword": "hi", "text": "hello there"}],
        "planned": [planned(2, "u:7", "see you"), planned(3, "u:8", "SECRET")]});
    std::fs::write(a.dir.path().join("writing/42.json"), writing.to_string()).unwrap();
    // Never moved.
    for secret in ["session.json", "e2ee/42.json", "outbox/42.json"] {
        let path = a.dir.path().join(secret);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"SECRET").unwrap();
    }
    a
}

#[test]
fn a_move_merges_everything_but_the_hidden_chat_after_both_numbers_agree() {
    a_whole_move(&full_device(), &device("42"));
}

/// The same between two devices that keep everything sealed, each under its own key: what
/// arrives is the same, and neither disk holds the words.
#[test]
fn a_sealed_account_moves_to_another_sealed_one_whole() {
    let lock = |device: &Device, key: u8| {
        let key = zalo_client::at_rest::DataKey::new([key; 32]);
        zalo_client::at_rest::set_key(device.dir.path(), "42", Some(key));
    };
    let a = full_device();
    lock(&a, 1);
    crate::cache::history::History::open(a.dir.path(), "42")
        .unwrap()
        .encrypt_all(&mut || Ok(()))
        .unwrap();
    crate::real::seal_drafts(a.dir.path(), "42");
    let b = device("42");
    lock(&b, 2);
    for words in ["hello from the computer", "half written"] {
        assert!(!on_disk(a.dir.path(), words), "{words}");
    }
    a_whole_move(&a, &b);
    assert!(!on_disk(b.dir.path(), "hello from the computer"));
}

fn on_disk(dir: &std::path::Path, needle: &str) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let path = e.path();
            if path.is_dir() {
                on_disk(&path, needle)
            } else {
                String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains(needle)
            }
        })
}

fn a_whole_move(a: &Device, b: &Device) {
    b.history("u:7", "3", "already on the phone");
    let sender = a.send();
    let receiver = b.transfer.receive(&shown_code(sender.as_ref()));
    confirm_both(sender.as_ref(), receiver.as_ref());
    received(receiver.as_ref());
    done(sender.as_ref());
    // Nothing is changed before the receiving side says so.
    assert_eq!(b.texts("u:7"), ["already on the phone"]);
    receiver.apply();
    done(receiver.as_ref());
    let mut texts = b.texts("u:7");
    texts.sort();
    assert_eq!(
        texts,
        [
            "already on the phone",
            "hello from the computer",
            "https://f/kept"
        ]
    );
    assert!(b.texts("u:8").is_empty(), "the hidden chat stayed");
    assert_eq!(
        b.downloaded("https://f/kept").map(|f| f.len()),
        Some(3 * 1024 * 1024)
    );
    {
        let core = b.transfer.model.lock();
        assert_eq!(
            core.state().organizer().note(&UserId::new("7")),
            Some("likes tea")
        );
        let draft = core.state().draft(&ConvId::new("u:7")).unwrap();
        assert_eq!(draft.text.text, "half written");
        let writing = core.state().writing();
        assert_eq!(writing.quick.len(), 1);
        // Only the chat that is not hidden, and switched off.
        assert_eq!(writing.planned.len(), 1);
        assert_eq!(writing.planned[0].conv, ConvId::new("u:7"));
        assert_eq!(
            writing.planned[0].state,
            zalor_model::writing::PlanState::Moved
        );
    }
    assert!(
        b.commands
            .try_iter()
            .any(|c| matches!(c, Command::SaveDraft { .. }))
    );
    assert!(b.staging_is_empty());
    for secret in ["session.json", "e2ee/42.json", "outbox/42.json"] {
        assert!(!b.dir.path().join(secret).exists(), "{secret}");
    }
}

#[test]
fn a_false_code_gets_nothing_and_a_saying_no_ends_it() {
    let a = device("42");
    let b = device("42");
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let mut wrong: Code = code::parse(&shown).unwrap();
    wrong.secret[0] ^= 1;
    let receiver = b.transfer.receive(&wrong.text().unwrap());
    assert_eq!(failed(receiver.as_ref()), Failure::Unreachable);
    assert!(matches!(sender.stage(), Stage::Waiting { .. }));
    // Not a code at all, or one that leads off the local network.
    assert_eq!(
        failed(b.transfer.receive("hello").as_ref()),
        Failure::BadCode
    );
    let away = through(&shown, "93.184.216.34:80".parse().unwrap());
    assert_eq!(failed(b.transfer.receive(&away).as_ref()), Failure::BadCode);

    let receiver = b.transfer.receive(&shown);
    wait(sender.as_ref(), "the number", |s| {
        matches!(s, Stage::Confirm { .. })
    });
    sender.confirm(false);
    assert_eq!(failed(receiver.as_ref()), Failure::Refused);
    assert_eq!(failed(sender.as_ref()), Failure::Cancelled);
    assert!(b.staging_is_empty());
}

#[test]
fn another_account_and_a_second_device_get_nothing() {
    let a = device("42");
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let first = device("42");
    let receiver = first.transfer.receive(&shown);
    wait(sender.as_ref(), "the number", |s| {
        matches!(s, Stage::Confirm { .. })
    });
    let second = device("42");
    let late = second.transfer.receive(&shown);
    assert_eq!(failed(late.as_ref()), Failure::Unreachable);
    sender.confirm(true);
    received(receiver.as_ref());

    let a = device("42");
    let sender = a.send();
    let other = device("43");
    let receiver = other.transfer.receive(&shown_code(sender.as_ref()));
    assert_eq!(failed(receiver.as_ref()), Failure::OtherAccount);
    assert_eq!(failed(sender.as_ref()), Failure::OtherAccount);
}

#[test]
fn a_recording_played_again_is_not_answered_with_anything() {
    let a = device("42");
    let b = device("42");
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let to = code::parse(&shown).unwrap().address;
    let listening = proxy(to, |_, b| Some(b));
    let receiver = b.transfer.receive(&through(&shown, listening.address));
    wait(sender.as_ref(), "the number", |s| {
        matches!(s, Stage::Confirm { .. })
    });
    drop(receiver);
    wait(sender.as_ref(), "the code again", |s| {
        matches!(s, Stage::Waiting { .. })
    });
    let recorded = listening.recorded.lock().unwrap().clone();
    let mut replay = TcpStream::connect(to).unwrap();
    replay.write_all(&recorded).unwrap();
    let mut answer = Vec::new();
    // The handshake is answered and then the port hangs up: the first message does not open.
    let _ = replay.read_to_end(&mut answer);
    assert!(answer.len() < 100, "{}", answer.len());
    assert!(matches!(sender.stage(), Stage::Waiting { .. }));
}

#[test]
fn a_cut_connection_goes_on_where_it_stopped() {
    let a = full_device();
    let b = device("42");
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let cutting = proxy(code::parse(&shown).unwrap().address, |at, b| {
        (at < 1_500_000).then_some(b)
    });
    let receiver = b.transfer.receive(&through(&shown, cutting.address));
    confirm_both(sender.as_ref(), receiver.as_ref());
    received(receiver.as_ref());
    assert!(cutting.connections.load(Ordering::SeqCst) >= 2);
    receiver.apply();
    done(receiver.as_ref());
    assert_eq!(
        b.downloaded("https://f/kept"),
        Some(vec![7; 3 * 1024 * 1024])
    );
}

#[test]
fn altered_data_is_refused_and_nothing_is_kept() {
    let a = full_device();
    let b = device("42");
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let altering = proxy(code::parse(&shown).unwrap().address, |at, b| {
        Some(if at == 1_000_000 { b ^ 1 } else { b })
    });
    let receiver = b.transfer.receive(&through(&shown, altering.address));
    confirm_both(sender.as_ref(), receiver.as_ref());
    assert_eq!(failed(receiver.as_ref()), Failure::Damaged);
    assert!(b.staging_is_empty());
    assert!(b.texts("u:7").is_empty() && b.downloaded("https://f/kept").is_none());
}

#[test]
fn pausing_waits_and_cancelling_leaves_nothing() {
    let a = full_device();
    let b = device("42");
    let sender = a.send();
    let receiver = b.transfer.receive(&shown_code(sender.as_ref()));
    receiver.pause(true);
    wait(receiver.as_ref(), "the pause", |s| {
        matches!(s, Stage::Paused { .. })
    });
    receiver.pause(false);
    wait(sender.as_ref(), "the number", |s| {
        matches!(s, Stage::Confirm { .. })
    });
    receiver.pause(true);
    sender.confirm(true);
    wait(receiver.as_ref(), "the pause", |s| {
        matches!(s, Stage::Paused { .. })
    });
    assert!(!b.staging_is_empty());
    drop(receiver);
    let until = Instant::now() + Duration::from_secs(10);
    while !b.staging_is_empty() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(b.texts("u:7").is_empty());
}

#[test]
fn the_port_closes_with_the_page_at_sign_out_and_when_its_time_is_over() {
    let closed = |address: SocketAddr| {
        let until = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(address).is_ok() {
            assert!(Instant::now() < until, "still listening");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let address = |s: &dyn Session| code::parse(&shown_code(s)).unwrap().address;

    let a = device("42");
    let sender = a.send();
    let at = address(sender.as_ref());
    drop(sender);
    closed(at);

    let sender = a.send();
    let at = address(sender.as_ref());
    a.transfer
        .model
        .lock()
        .state_mut()
        .apply(ClientEvent::LoggedOut { reason: None });
    assert_eq!(failed(sender.as_ref()), Failure::NotSignedIn);
    closed(at);

    let mut brief = device("42");
    brief.transfer.limits.pairing = Duration::from_millis(300);
    let sender = brief.send();
    assert_eq!(failed(sender.as_ref()), Failure::Expired);
}

/// A sending side that holds the secret and does what `script` says after the welcome.
fn hostile(script: impl FnOnce(&mut Channel) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let secret = [5; code::SECRET];
    let code = Code {
        address: listener.local_addr().unwrap(),
        secret,
    };
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let alive = || Ok(());
        let second = Duration::from_secs(5);
        let mut channel = Channel::accept(stream, &key(&secret), second, &alive).unwrap();
        greet(&mut channel);
        script(&mut channel);
        std::thread::sleep(second);
    });
    code.text().unwrap()
}

/// Welcomes with a manifest of `size` bytes and answers the first request with `pieces`.
fn feed(channel: &mut Channel, size: u64, pieces: Vec<Vec<u8>>) {
    let welcome = Reply::Welcome {
        manifest: size,
        resume: wire::hex(&[1; 32]),
    };
    let _ = wire::reply(channel, &welcome);
    let alive = || Ok(());
    if let Ok(Ask::Get { item: MANIFEST, .. }) =
        wire::read_ask(channel, Duration::from_secs(5), &alive)
    {
        for piece in pieces {
            let _ = wire::data(channel, &piece);
        }
    }
}

#[test]
fn a_hostile_sending_side_is_held_to_the_limits() {
    let b = device("42");
    let refused = |code: String| failed(b.transfer.receive(&code).as_ref());
    // A list of what comes that is larger than any.
    let huge = hostile(|c| feed(c, u64::MAX, Vec::new()));
    assert_eq!(refused(huge), Failure::Damaged);
    // More than was asked for.
    let more = hostile(|c| feed(c, 10, vec![vec![b'x'; 8], vec![b'x'; 8]]));
    assert_eq!(refused(more), Failure::Damaged);
    // A stream of nothing, without end.
    let empty = hostile(|c| feed(c, 10, vec![Vec::new(); 100]));
    assert_eq!(refused(empty), Failure::Damaged);
    // Parts that are too large, of another account, or named twice.
    let part = |kind, size| Item {
        kind,
        size,
        url: "https://f/x".into(),
        name: "../../x".into(),
        saved: true,
    };
    let manifest = |uid: &str, items| Manifest {
        version: VERSION,
        uid: uid.into(),
        id: String::new(),
        cut: false,
        items,
        unread: Vec::new(),
    };
    for bad in [
        manifest("42", vec![part(Kind::File, u64::MAX)]),
        manifest("42", vec![part(Kind::History, 1 << 40)]),
        manifest("43", Vec::new()),
        manifest("42", vec![part(Kind::Drafts, 1), part(Kind::Drafts, 1)]),
    ] {
        assert!(!bad.sound("42"), "{bad:?}");
        let bytes = serde_json::to_vec(&bad).unwrap();
        let code = hostile(move |c| feed(c, bytes.len() as u64, vec![bytes]));
        assert_eq!(refused(code), Failure::Damaged);
    }
    assert!(b.staging_is_empty());
    let _ = Answer::Data(Vec::new());
}

/// The sending side's part until its value is shown.
fn greet(channel: &mut Channel) {
    let alive = || Ok(());
    let wait = Duration::from_secs(5);
    let _ = wire::read_ask(channel, wait, &alive).unwrap();
    let value = wire::hex(&[2; 32]);
    wire::reply(channel, &Reply::Value { value }).unwrap();
    let _ = wire::read_ask(channel, wait, &alive).unwrap();
}

/// The connecting side of a man in the middle who has the code: a hello committing to
/// `committed`, then `shown`.
fn knock(code: &str, committed: [u8; 32], shown: [u8; 32]) -> (Channel, [u8; 32]) {
    let code = code::parse(code).unwrap();
    let alive = || Ok(());
    let wait = Duration::from_secs(5);
    let stream = TcpStream::connect(code.address).unwrap();
    let mut channel = Channel::connect(stream, &key(&code.secret), wait, &alive).unwrap();
    let hello = Ask::Hello {
        version: VERSION,
        uid: "42".into(),
        commit: wire::hex(&commitment(&committed)),
    };
    wire::ask(&mut channel, &hello).unwrap();
    let Ok(Answer::Reply(Reply::Value { value })) = wire::read_answer(&mut channel, wait, &alive)
    else {
        panic!("no value");
    };
    let shown = Ask::Reveal {
        value: wire::hex(&shown),
    };
    wire::ask(&mut channel, &shown).unwrap();
    (channel, wire::unhex(&value).unwrap())
}

#[test]
fn a_man_in_the_middle_cannot_choose_the_number() {
    let a = device("42");
    let b = device("42");
    let sender = a.send();
    let code = shown_code(sender.as_ref());
    let alive = || Ok(());
    let long = Duration::from_secs(5);

    // A value other than the one committed to ends the connection without a number.
    let (mut wrong, _) = knock(&code, [1; 32], [3; 32]);
    assert!(wire::read_answer(&mut wrong, long, &alive).is_err());
    assert!(matches!(sender.stage(), Stage::Waiting { .. }));

    // In the middle: each half has its own handshake and values, and the numbers differ.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let real = code::parse(&code).unwrap();
    let fake = through(&code, listener.local_addr().unwrap());
    let secret = real.secret;
    let middle = std::thread::spawn(move || {
        let alive = || Ok(());
        let (stream, _) = listener.accept().unwrap();
        let mut to_receiver = Channel::accept(stream, &key(&secret), long, &alive).unwrap();
        greet(&mut to_receiver);
        wire::reply(&mut to_receiver, &Reply::Wait).unwrap();
        to_receiver
    });
    let receiver = b.transfer.receive(&fake);
    let held = middle.join().unwrap();
    let Stage::Compare { number: theirs } = wait(receiver.as_ref(), "a number", |s| {
        matches!(s, Stage::Compare { .. })
    }) else {
        unreachable!()
    };
    let (channel, _) = knock(&code, [4; 32], [4; 32]);
    let ours = wait(sender.as_ref(), "the number", |s| {
        matches!(s, Stage::Confirm { .. })
    });
    let Stage::Confirm { number, .. } = ours else {
        unreachable!()
    };
    assert_ne!(number, theirs);
    drop((held, channel));
}

#[test]
fn trying_again_and_again_for_a_number_ends_the_move() {
    let a = device("42");
    let sender = a.send();
    let code = shown_code(sender.as_ref());
    // Each learns what the number would be and goes away.
    for _ in 0..10 {
        drop(knock(&code, [1; 32], [1; 32]));
    }
    assert_eq!(failed(sender.as_ref()), Failure::Busy);
}

#[test]
fn a_neighbour_without_the_code_does_not_end_the_move() {
    let a = device("42");
    let sender = a.send();
    let address = code::parse(&shown_code(sender.as_ref())).unwrap().address;
    for _ in 0..30 {
        if let Ok(mut stream) = TcpStream::connect(address) {
            let _ = stream.write_all(&[0, 3, 1, 2, 3]);
            let _ = stream.read(&mut [0; 8]);
        }
    }
    assert!(matches!(sender.stage(), Stage::Waiting { .. }));
}

#[test]
fn a_connection_lost_in_the_first_part_is_taken_up_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let secret = [6; code::SECRET];
    let code = Code {
        address: listener.local_addr().unwrap(),
        secret,
    };
    let (came_back, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let alive = || Ok(());
        let wait = Duration::from_secs(5);
        let resume = [7; 32];
        for psk in [key(&secret), resume] {
            let (stream, _) = listener.accept().unwrap();
            let mut channel = Channel::accept(stream, &psk, wait, &alive).unwrap();
            greet(&mut channel);
            let welcome = Reply::Welcome {
                manifest: 10,
                resume: wire::hex(&resume),
            };
            wire::reply(&mut channel, &welcome).unwrap();
            let first = wire::read_ask(&mut channel, wait, &alive);
            assert!(matches!(first, Ok(Ask::Get { item: MANIFEST, .. })));
        }
        came_back.send(()).unwrap();
    });
    let b = device("42");
    let _receiver = b.transfer.receive(&code.text().unwrap());
    seen.recv_timeout(Duration::from_secs(20))
        .expect("back with the new key");
}

#[test]
fn chats_shown_without_knowing_the_hidden_ones_are_not_sent() {
    let a = device_before_hidden("42");
    {
        let mut core = a.transfer.model.lock();
        let state = core.state_mut();
        state.apply(ClientEvent::List(ListEvent::HiddenUnavailable));
        state.show_chats_anyway();
        assert!(!state.hidden_withheld());
    }
    assert_eq!(failed(a.send().as_ref()), Failure::HiddenUnknown);
}

/// Forwards one connection to `to`, `cut` bytes of its answers, and then nothing listens.
fn once(to: SocketAddr, cut: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (client, _) = listener.accept().unwrap();
        drop(listener);
        let server = TcpStream::connect(to).unwrap();
        let (mut from, mut into) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut from, &mut into);
        });
        let _ = std::io::copy(&mut (&server).take(cut as u64), &mut (&client));
        let _ = client.shutdown(std::net::Shutdown::Both);
        let _ = server.shutdown(std::net::Shutdown::Both);
    });
    address
}

/// What a receiving device that closed has kept is completed with a new code of the same move.
#[test]
fn a_new_code_takes_up_what_had_arrived() {
    let a = full_device();
    let mut b = device("42");
    b.transfer.limits.idle = Duration::from_secs(1);
    let sender = a.send();
    let shown = shown_code(sender.as_ref());
    let cut = once(code::parse(&shown).unwrap().address, 2_500_000);
    let receiver = b.transfer.receive(&through(&shown, cut));
    confirm_both(sender.as_ref(), receiver.as_ref());
    assert_eq!(failed(receiver.as_ref()), Failure::Expired);
    let kept: u64 = std::fs::read_dir(b.dir.path().join(DIR).join("42"))
        .unwrap()
        .map(|f| f.unwrap().metadata().unwrap().len())
        .sum();
    assert!(kept > 1_000_000, "{kept}");
    wait(sender.as_ref(), "the loss", |s| {
        matches!(s, Stage::Lost { .. })
    });
    sender.renew();
    let next = wait(
        sender.as_ref(),
        "a new code",
        |s| matches!(s, Stage::Waiting { code, .. } if *code != shown),
    );
    let Stage::Waiting { code, .. } = next else {
        unreachable!()
    };
    let receiver = b.transfer.receive(&code);
    confirm_both(sender.as_ref(), receiver.as_ref());
    received(receiver.as_ref());
    receiver.apply();
    done(receiver.as_ref());
    assert_eq!(
        b.downloaded("https://f/kept"),
        Some(vec![7; 3 * 1024 * 1024])
    );
    assert!(b.staging_is_empty());
}

#[test]
fn a_move_by_file_merges_what_a_move_would() {
    let a = full_device();
    let b = device("42");
    let file = a.dir.path().join("out.zalorbak");
    let password = |p: &str| zalor_ui::Password(p.into());
    let options = SendOptions {
        what: What::All,
        ..SendOptions::default()
    };
    done(
        a.transfer
            .save_file(file.clone(), password("pw"), options)
            .as_ref(),
    );
    let wrong = b.transfer.open_file(file.clone(), password("no"));
    assert_eq!(failed(wrong.as_ref()), Failure::WrongPassword);
    let other = device("43");
    let theirs = other.transfer.open_file(file.clone(), password("pw"));
    assert_eq!(failed(theirs.as_ref()), Failure::OtherAccount);
    let open = b.transfer.open_file(file, password("pw"));
    received(open.as_ref());
    assert!(b.texts("u:7").is_empty(), "nothing before the yes");
    open.apply();
    done(open.as_ref());
    assert_eq!(b.texts("u:7").len(), 2);
    assert!(b.texts("u:8").is_empty(), "the hidden chat stayed");
    assert!(
        b.transfer
            .model
            .lock()
            .state()
            .draft(&ConvId::new("u:7"))
            .is_some()
    );
    assert!(b.staging_is_empty());
}

#[test]
fn a_part_that_cannot_be_read_is_said_and_the_rest_moves() {
    let a = full_device();
    std::fs::write(a.dir.path().join("drafts/42.json"), b"not json").unwrap();
    let b = device("42");
    let sender = a.send();
    let receiver = b.transfer.receive(&shown_code(sender.as_ref()));
    confirm_both(sender.as_ref(), receiver.as_ref());
    received(receiver.as_ref());
    assert!(sender.unread().drafts && receiver.unread().drafts);
    receiver.apply();
    done(receiver.as_ref());
    assert!(!b.texts("u:7").is_empty());
}

/// Saves `a` into a file and returns where.
fn saved(a: &Device, password: &str) -> std::path::PathBuf {
    let file = a.dir.path().join("out.zalorbak");
    let options = SendOptions {
        what: What::All,
        ..SendOptions::default()
    };
    done(
        a.transfer
            .save_file(file.clone(), zalor_ui::Password(password.into()), options)
            .as_ref(),
    );
    file
}

#[test]
fn a_file_tells_the_other_device_what_could_not_be_read() {
    let a = full_device();
    std::fs::write(a.dir.path().join("drafts/42.json"), b"not json").unwrap();
    let b = device("42");
    let open = b
        .transfer
        .open_file(saved(&a, ""), zalor_ui::Password(String::new()));
    received(open.as_ref());
    assert!(open.unread().drafts);
}

#[test]
fn a_file_is_read_in_pieces_with_a_limit_for_each_part() {
    use crate::backup::archive;
    let files = vec![("drafts/42.json".to_owned(), vec![b' '; 30_000])];
    let bytes = archive::write_archive_in_pieces(files.into_iter().map(Ok), 0).unwrap();
    let mut taken = 0;
    let mut take = |_: &str, _: Vec<u8>| {
        taken += 1;
        Ok(())
    };
    assert!(archive::read_archive_in_pieces(&bytes[..], 29_999, &mut take).is_err());
    assert!(archive::read_archive_in_pieces(&bytes[..], 1_000, &mut take).is_err());
    archive::read_archive_in_pieces(&bytes[..], 30_000, &mut take).unwrap();
    assert_eq!(taken, 1);
    // What "Restore" reads.
    assert_eq!(archive::read_archive(&bytes).unwrap().len(), 1);
}

#[test]
fn deleting_the_history_removes_what_a_move_left() {
    let a = full_device();
    let b = device("42");
    let open = b
        .transfer
        .open_file(saved(&a, "pw"), zalor_ui::Password("pw".into()));
    received(open.as_ref());
    let dirs = crate::storage::Dirs {
        data: b.dir.path().to_owned(),
        cache: b.dir.path().join("cache"),
        temp: b.dir.path().join("temp"),
        config: None,
        old_history: None,
    };
    crate::storage::clear_history(&dirs, "42", 1).unwrap();
    assert!(b.staging_is_empty());
}

#[test]
fn what_a_move_left_goes_after_its_day_in_an_app_that_stays_open() {
    let b = device("42");
    let dir = b.dir.path().join(DIR).join("42");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("list"), b"{}").unwrap();
    super::receive::linger(
        b.dir.path(),
        "42",
        Duration::from_millis(200),
        Duration::from_millis(20),
    );
    assert!(!dir.exists());
}
