//! The receiving side: connects, takes everything into a folder of its own, and only then
//! merges it.

use std::fs;
use std::io::Write as _;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore as _};

use zalor_ui::move_api::{Failure, Stage};

use super::channel::{Broken, Channel, commitment, key};
use super::code::Code;
use super::payload::{Kind, MAX_MANIFEST, Manifest};
use super::send::seconds_left;
use super::wire::{self, Answer, Ask, MANIFEST, Refusal, Reply, VERSION, WINDOW};
use super::{DIR, Watch, merge};

const CONNECT: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(30);
/// Tries before a first connection is given up.
const FIRST_TRIES: u32 = 3;
/// Space left free on the disk.
const SPARE: u64 = 200 * 1024 * 1024;

/// The folder what arrives waits in. It goes with the move, except when zalor closes under it or
/// the connection is given up: then what has arrived stays, for a new code of the same move.
pub(super) struct Staging {
    dir: PathBuf,
    keep: bool,
}

/// The file the list of what comes is kept in, beside the parts.
const LIST: &str = "list";

impl Staging {
    pub(super) fn new(data: &Path, uid: &str) -> Result<Self, Failure> {
        let dir = data.join(DIR).join(uid);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|_| Failure::Disk)?;
        Ok(Self { dir, keep: false })
    }

    pub(super) fn path(&self) -> &Path {
        &self.dir
    }

    pub(super) fn clear(&self) -> Result<(), Failure> {
        for entry in fs::read_dir(&self.dir)
            .map_err(|_| Failure::Disk)?
            .flatten()
        {
            fs::remove_file(entry.path()).map_err(|_| Failure::Disk)?;
        }
        Ok(())
    }

    /// Notes what the parts here are of, so that no sweep takes them for leftovers.
    pub(super) fn list(&self, manifest: &Manifest) -> Result<(), Failure> {
        let list = serde_json::to_vec(manifest).map_err(|_| Failure::Disk)?;
        fs::write(self.dir.join(LIST), list).map_err(|_| Failure::Disk)
    }

    /// Keeps the parts here when they are of the very list `list` is; else starts anew.
    fn take_up(&self, list: &[u8]) -> Result<(), Failure> {
        let file = self.dir.join(LIST);
        if fs::read(&file).is_ok_and(|kept| kept == list) {
            return Ok(());
        }
        self.clear()?;
        fs::write(file, list).map_err(|_| Failure::Disk)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// Keeps looking until what a move left of `uid` is gone, so that it does not outlive its day in
/// an app that stays open.
pub(super) fn linger(data: &Path, uid: &str, age: Duration, every: Duration) {
    while data.join(DIR).join(uid).exists() {
        std::thread::sleep(every);
        sweep(data, age);
    }
}

/// Removes what moves left more than `age` ago.
pub(super) fn sweep(data: &Path, age: Duration) {
    let Ok(entries) = fs::read_dir(data.join(DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let started = fs::metadata(dir.join(LIST)).and_then(|m| m.modified());
        if !started.is_ok_and(|at| at.elapsed().is_ok_and(|e| e < age)) {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

struct Guest<'a> {
    watch: &'a Watch,
    code: &'a Code,
    staging: Staging,
    /// The key from the code.
    psk: [u8; 32],
    /// The key the sending side gave for coming back, and whether to use it.
    resume: Option<[u8; 32]>,
    try_resume: bool,
    /// The sending side has said yes.
    paired: bool,
    manifest: Option<Manifest>,
    done: u64,
    /// When something last arrived.
    heard: Instant,
    /// However slowly the other side feeds, the move is over then.
    end: Instant,
    since: Option<(Instant, u64)>,
}

/// Why a connection ended without everything.
enum End {
    Broken(Broken),
    Paused,
}

impl From<Broken> for End {
    fn from(broken: Broken) -> Self {
        Self::Broken(broken)
    }
}

fn refused(why: &Refusal) -> Failure {
    match why {
        Refusal::Version => Failure::Version,
        Refusal::Account => Failure::OtherAccount,
        Refusal::Busy => Failure::Busy,
        Refusal::No => Failure::Refused,
        Refusal::Cancelled => Failure::Cancelled,
    }
}

pub(super) fn run(watch: &Watch, code: &Code) -> Result<(), Failure> {
    let mut guest = Guest {
        watch,
        code,
        staging: Staging::new(&watch.transfer.data, &watch.uid)?,
        psk: key(&code.secret),
        resume: None,
        try_resume: false,
        paired: false,
        manifest: None,
        done: 0,
        heard: Instant::now(),
        end: Instant::now() + watch.transfer.limits.total,
        since: None,
    };
    if let Err(failure) = guest.fetch() {
        // The connection's troubles leave what has arrived; a no or a cancel does not.
        guest.staging.keep = matches!(failure, Failure::Expired | Failure::Unreachable);
        return Err(failure);
    }
    let manifest = guest.manifest.take().ok_or(Failure::Damaged)?;
    let staging = guest.staging;
    let prefs = manifest
        .items
        .iter()
        .position(|i| i.kind == Kind::Prefs)
        .and_then(|i| fs::read(staging.path().join(i.to_string())).ok())
        .unwrap_or_default();
    watch.shared.set(Stage::Received {
        prefs: Arc::new(prefs),
    });
    let until = Instant::now() + watch.transfer.limits.total;
    while !watch.shared.apply.load(Ordering::SeqCst) {
        watch.check()?;
        if Instant::now() >= until {
            return Err(Failure::Expired);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    watch.shared.set(Stage::Applying);
    merge::apply(watch, staging.path(), &manifest)?;
    watch.shared.set(Stage::Done { cut: manifest.cut });
    Ok(())
}

impl Guest<'_> {
    /// Connects, again after a lost connection, until everything is in the folder.
    fn fetch(&mut self) -> Result<(), Failure> {
        let idle = self.watch.transfer.limits.idle;
        let mut tries = 0;
        loop {
            self.watch.check()?;
            if Instant::now() >= self.end {
                return Err(Failure::Expired);
            }
            if self.watch.shared.pause.load(Ordering::SeqCst) {
                self.watch.shared.set(Stage::Paused {
                    done: self.done,
                    total: self.total(),
                });
                if self.heard.elapsed() >= idle {
                    return Err(Failure::Expired);
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            match self.connection() {
                Ok(()) => return Ok(()),
                Err(End::Paused) => {
                    self.heard = Instant::now();
                }
                Err(End::Broken(Broken::Stop(failure))) => return Err(failure),
                Err(End::Broken(Broken::Bad)) => return Err(Failure::Damaged),
                Err(End::Broken(Broken::Lost)) if !self.paired => {
                    tries += 1;
                    if tries >= FIRST_TRIES {
                        return Err(Failure::Unreachable);
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
                Err(End::Broken(Broken::Lost)) => {
                    if self.heard.elapsed() >= idle {
                        return Err(Failure::Expired);
                    }
                    self.since = None;
                    self.watch.shared.set(Stage::Lost {
                        done: self.done,
                        total: self.total(),
                    });
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        }
    }

    fn total(&self) -> u64 {
        self.manifest.as_ref().map_or(0, Manifest::total)
    }

    fn connection(&mut self) -> Result<(), End> {
        let watch = self.watch;
        let alive = || watch.check();
        let stream =
            TcpStream::connect_timeout(&self.code.address, CONNECT).map_err(Broken::from)?;
        let handshake = watch.transfer.limits.handshake;
        let psk = self.resume.filter(|_| self.try_resume).unwrap_or(self.psk);
        let mut channel = Channel::connect(stream, &psk, handshake, &alive).inspect_err(|_| {
            // The sending side may not have had the request that would have made it change
            // keys: the other one next time.
            if self.manifest.is_none() {
                self.try_resume = !self.try_resume;
            }
        })?;
        let mut value = [0; 32];
        OsRng.try_fill_bytes(&mut value).map_err(|_| Broken::Lost)?;
        let hello = Ask::Hello {
            version: VERSION,
            uid: watch.uid.clone(),
            commit: wire::hex(&commitment(&value)),
        };
        wire::ask(&mut channel, &hello)?;
        let theirs = match wire::read_answer(&mut channel, ANSWER, &alive)? {
            Answer::Reply(Reply::Value { value }) => wire::unhex(&value).ok_or(Broken::Bad)?,
            Answer::Reply(Reply::Refused(why)) => return Err(Broken::Stop(refused(&why)).into()),
            _ => return Err(Broken::Bad.into()),
        };
        wire::ask(
            &mut channel,
            &Ask::Reveal {
                value: wire::hex(&value),
            },
        )?;
        let number = channel.number(&value, &theirs);
        // A side that only ever says "wait" is given up on.
        let answered = Instant::now() + watch.transfer.limits.confirm + handshake;
        let (size, resume) = loop {
            if Instant::now() >= answered {
                return Err(Broken::Stop(Failure::Expired).into());
            }
            match wire::read_answer(&mut channel, ANSWER, &alive)? {
                Answer::Reply(Reply::Wait) => {
                    watch.shared.set(Stage::Compare {
                        number: number.clone(),
                    });
                }
                Answer::Reply(Reply::Welcome { manifest, resume }) => break (manifest, resume),
                Answer::Reply(Reply::Refused(why)) => {
                    return Err(Broken::Stop(refused(&why)).into());
                }
                Answer::Reply(Reply::Value { .. }) | Answer::Data(_) => {
                    return Err(Broken::Bad.into());
                }
            }
        };
        self.resume = Some(wire::unhex(&resume).ok_or(Broken::Bad)?);
        self.heard = Instant::now();
        let got = self.take(&mut channel, size);
        if let Err(End::Broken(Broken::Stop(Failure::Cancelled))) = &got
            && watch.shared.stopped()
        {
            let _ = wire::ask(&mut channel, &Ask::Cancel);
        }
        got
    }

    /// Asks for `len` bytes of `item` from `offset` and gives each piece to `write`. Never
    /// takes more than was asked for.
    fn window(
        &mut self,
        channel: &mut Channel,
        item: u32,
        offset: u64,
        len: u64,
        write: &mut dyn FnMut(&[u8]) -> Result<(), Failure>,
    ) -> Result<(), End> {
        let watch = self.watch;
        let end = self.end;
        let alive = || {
            watch.check()?;
            (Instant::now() < end).then_some(()).ok_or(Failure::Expired)
        };
        wire::ask(channel, &Ask::Get { item, offset, len })?;
        // The sending side changes keys at the first request it gets.
        self.try_resume = true;
        self.paired = true;
        let mut left = len;
        while left > 0 {
            match wire::read_answer(channel, ANSWER, &alive)? {
                Answer::Data(bytes) => {
                    let n = bytes.len() as u64;
                    if n == 0 || n > left {
                        return Err(Broken::Bad.into());
                    }
                    write(&bytes).map_err(Broken::Stop)?;
                    left -= n;
                    self.heard = Instant::now();
                }
                Answer::Reply(Reply::Refused(why)) => {
                    return Err(Broken::Stop(refused(&why)).into());
                }
                Answer::Reply(_) => return Err(Broken::Bad.into()),
            }
        }
        Ok(())
    }

    fn take(&mut self, channel: &mut Channel, size: u64) -> Result<(), End> {
        if self.manifest.is_none() {
            if size == 0 || size > MAX_MANIFEST {
                return Err(Broken::Bad.into());
            }
            let mut bytes = Vec::new();
            while (bytes.len() as u64) < size {
                let at = bytes.len() as u64;
                self.window(channel, MANIFEST, at, (size - at).min(WINDOW), &mut |b| {
                    bytes.extend_from_slice(b);
                    Ok(())
                })?;
            }
            let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| Broken::Bad)?;
            if !manifest.sound(&self.watch.uid) {
                return Err(Broken::Bad.into());
            }
            self.staging.take_up(&bytes).map_err(Broken::Stop)?;
            self.watch
                .shared
                .set_unread(super::payload::parts(&manifest.unread));
            let free = fs4::available_space(self.staging.path()).map_err(|_| Broken::Lost)?;
            if manifest.total().saturating_add(SPARE) > free {
                return Err(Broken::Stop(Failure::Disk).into());
            }
            self.manifest = Some(manifest);
        }
        let sizes: Vec<u64> = self
            .manifest
            .iter()
            .flat_map(|m| &m.items)
            .map(|i| i.size)
            .collect();
        let total = self.total();
        let mut before = 0;
        for (i, size) in sizes.into_iter().enumerate() {
            let path = self.staging.path().join(i.to_string());
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|_| Broken::Stop(Failure::Disk))?;
            let mut have = file
                .metadata()
                .map_err(|_| Broken::Stop(Failure::Disk))?
                .len();
            let item = u32::try_from(i).map_err(|_| Broken::Bad)?;
            // A part kept from before counts only if it is not longer than announced.
            if have > size {
                file.set_len(0).map_err(|_| Broken::Stop(Failure::Disk))?;
                have = 0;
            }
            while have < size {
                if self.watch.shared.pause.load(Ordering::SeqCst) {
                    return Err(End::Paused);
                }
                let len = (size - have).min(WINDOW);
                let (start, from) = *self.since.get_or_insert((Instant::now(), before + have));
                self.window(channel, item, have, len, &mut |b| {
                    file.write_all(b).map_err(|_| Failure::Disk)?;
                    have += b.len() as u64;
                    Ok(())
                })?;
                self.done = before + have;
                self.watch.shared.set(Stage::Running {
                    done: self.done,
                    total,
                    seconds_left: seconds_left(start, self.done - from, total - self.done),
                });
            }
            before += size;
        }
        wire::ask(channel, &Ask::Done)?;
        Ok(())
    }
}
