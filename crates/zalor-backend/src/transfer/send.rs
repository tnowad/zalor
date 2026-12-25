//! The sending side: a port that is open only while the move runs, one device at a time.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore as _};
use zalor_model::QrImage;
use zalor_ui::move_api::{Failure, SendOptions, Stage};

use super::channel::{Broken, Channel, PAYLOAD, commitment, key};
use super::code::{Code, SECRET};
use super::payload::{self, Payload};
use super::wire::{self, Ask, MANIFEST, Refusal, Reply, VERSION, WINDOW};
use super::{Watch, local_address, reachable};

/// How long a connection has to show it holds the secret.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// Connections from one address that did not: after this many it is not listened to. A
/// neighbour can then not end the move, and the secret is too long to guess.
const MAX_BAD: u32 = 20;
/// The most addresses counted; a new one beyond them is not listened to.
const MAX_ADDRESSES: usize = 256;
/// Connections that held the secret, were shown this side's value and went without the user's
/// yes: each is one more try at matching numbers, so after this many the move ends.
const MAX_UNCONFIRMED: u32 = 10;
/// How often a device that waits for the user's answer hears from here.
const WAIT_EVERY: Duration = Duration::from_millis(500);

/// What lasts from one connection to the next.
struct Host {
    payload: Payload,
    address: SocketAddr,
    /// Where each item starts among all the bytes.
    starts: Vec<u64>,
    code: String,
    qr: Arc<QrImage>,
    psk: [u8; 32],
    /// The key a confirmed device comes back with.
    resume: Option<[u8; 32]>,
    /// The confirmed device has used it: the code's secret is worth nothing now.
    paired: bool,
    done: u64,
    bad: HashMap<IpAddr, u32>,
    unconfirmed: u32,
    /// When the port closes unless something happens.
    deadline: Instant,
}

fn qr(text: &str) -> Option<QrImage> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(QrImage::Modules {
        size: code.width(),
        dark: code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    })
}

pub(super) fn run(watch: &Watch, options: &SendOptions) -> Result<(), Failure> {
    watch.check()?;
    let transfer = &watch.transfer;
    let ip = local_address(transfer.loopback).ok_or(Failure::NoNetwork)?;
    let payload = payload::collect(
        &transfer.model,
        &transfer.data,
        &watch.uid,
        options,
        &|| watch.check(),
    )?;
    let listener = TcpListener::bind((ip, 0)).map_err(|_| Failure::NoNetwork)?;
    listener
        .set_nonblocking(true)
        .map_err(|_| Failure::NoNetwork)?;
    let mut secret = [0; SECRET];
    OsRng
        .try_fill_bytes(&mut secret)
        .map_err(|_| Failure::NoNetwork)?;
    let code = Code {
        address: listener.local_addr().map_err(|_| Failure::NoNetwork)?,
        secret,
    };
    let text = code.text().ok_or(Failure::NoNetwork)?;
    let picture = code.qr_text().as_deref().and_then(qr);
    let starts = payload
        .list
        .items
        .iter()
        .scan(0, |at, item| {
            let start = *at;
            *at += item.size;
            Some(start)
        })
        .collect();
    let limits = transfer.limits;
    let end = Instant::now() + limits.total;
    let mut host = Host {
        payload,
        address: code.address,
        starts,
        code: text,
        qr: Arc::new(picture.ok_or(Failure::NoNetwork)?),
        psk: key(&code.secret),
        resume: None,
        paired: false,
        done: 0,
        bad: HashMap::new(),
        unconfirmed: 0,
        deadline: Instant::now() + limits.pairing,
    };
    watch
        .shared
        .set_unread(payload::parts(&host.payload.list.unread));
    loop {
        watch.check()?;
        if watch.shared.renew.swap(false, Ordering::SeqCst) {
            host.renew(transfer.limits.pairing)?;
        }
        let now = Instant::now();
        if now >= host.deadline || now >= end {
            return Err(Failure::Expired);
        }
        watch.shared.set(host.waiting(now));
        match listener.accept() {
            Ok((stream, peer))
                if reachable(peer.ip(), transfer.loopback) && host.listened_to(peer.ip()) =>
            {
                match host.serve(watch, stream, end) {
                    Ok(()) => return Ok(()),
                    Err(Broken::Stop(failure)) => return Err(failure),
                    Err(Broken::Lost) => {}
                    Err(Broken::Bad) => *host.bad.entry(peer.ip()).or_default() += 1,
                }
                if host.unconfirmed >= MAX_UNCONFIRMED {
                    return Err(Failure::Busy);
                }
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

impl Host {
    fn listened_to(&self, from: IpAddr) -> bool {
        self.bad
            .get(&from)
            .map_or(self.bad.len() < MAX_ADDRESSES, |bad| *bad < MAX_BAD)
    }

    /// A new code for the same move, for a device that lost the key with its restart.
    fn renew(&mut self, pairing: Duration) -> Result<(), Failure> {
        let mut secret = [0; SECRET];
        OsRng
            .try_fill_bytes(&mut secret)
            .map_err(|_| Failure::NoNetwork)?;
        let code = Code {
            address: self.address,
            secret,
        };
        self.code = code.text().ok_or(Failure::NoNetwork)?;
        let picture = code.qr_text().as_deref().and_then(qr);
        self.qr = Arc::new(picture.ok_or(Failure::NoNetwork)?);
        self.psk = key(&secret);
        self.resume = None;
        self.paired = false;
        self.deadline = Instant::now() + pairing;
        Ok(())
    }

    fn total(&self) -> u64 {
        self.payload.list.total()
    }

    fn waiting(&self, now: Instant) -> Stage {
        if self.paired {
            return Stage::Lost {
                done: self.done,
                total: self.total(),
            };
        }
        Stage::Waiting {
            code: self.code.clone(),
            qr: self.qr.clone(),
            seconds_left: self.deadline.saturating_duration_since(now).as_secs(),
            bytes: self.total(),
            cut: self.payload.list.cut,
        }
    }

    /// Shows the number and waits for the user, telling the other side meanwhile.
    fn confirmed(
        &mut self,
        watch: &Watch,
        channel: &mut Channel,
        number: &str,
    ) -> Result<(), Broken> {
        *watch
            .shared
            .answer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let until = Instant::now() + watch.transfer.limits.confirm;
        let mut told = Instant::now();
        wire::reply(channel, &Reply::Wait)?;
        loop {
            watch.check().map_err(Broken::Stop)?;
            match watch.shared.answer() {
                Some(true) => return Ok(()),
                Some(false) => {
                    let _ = wire::reply(channel, &Reply::Refused(Refusal::No));
                    return Err(Broken::Stop(Failure::Cancelled));
                }
                None => {}
            }
            let now = Instant::now();
            if now >= until {
                return Err(Broken::Stop(Failure::Expired));
            }
            watch.shared.set(Stage::Confirm {
                number: number.to_owned(),
                bytes: self.total(),
                seconds_left: until.saturating_duration_since(now).as_secs(),
                cut: self.payload.list.cut,
            });
            if now - told >= WAIT_EVERY {
                told = now;
                wire::reply(channel, &Reply::Wait)?;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// One connection, to its end. `Ok` when everything has been taken.
    fn serve(&mut self, watch: &Watch, stream: TcpStream, end: Instant) -> Result<(), Broken> {
        let alive = || {
            watch.check()?;
            if Instant::now() < end {
                Ok(())
            } else {
                Err(Failure::Expired)
            }
        };
        let psk = match self.resume {
            Some(resume) if self.paired => resume,
            _ => self.psk,
        };
        let mut channel = Channel::accept(stream, &psk, HANDSHAKE, &alive)?;
        let Ask::Hello {
            version,
            uid,
            commit,
        } = wire::read_ask(&mut channel, HANDSHAKE, &alive)?
        else {
            return Err(Broken::Bad);
        };
        let refusal = if version != VERSION {
            Some((Refusal::Version, Failure::Version))
        } else if uid != watch.uid {
            Some((Refusal::Account, Failure::OtherAccount))
        } else {
            None
        };
        if let Some((refusal, failure)) = refusal {
            let _ = wire::reply(&mut channel, &Reply::Refused(refusal));
            return Err(Broken::Stop(failure));
        }
        let commit = wire::unhex(&commit).ok_or(Broken::Bad)?;
        let mut value = [0; 32];
        OsRng.try_fill_bytes(&mut value).map_err(|_| Broken::Lost)?;
        // From here the other end can tell what the number would be: until the user says yes,
        // however this ends, it was a try.
        if !self.paired {
            self.unconfirmed += 1;
        }
        let shown = Reply::Value {
            value: wire::hex(&value),
        };
        wire::reply(&mut channel, &shown)?;
        let Ask::Reveal { value: theirs } = wire::read_ask(&mut channel, HANDSHAKE, &alive)? else {
            return Err(Broken::Bad);
        };
        let theirs = wire::unhex(&theirs).ok_or(Broken::Bad)?;
        if commitment(&theirs) != commit {
            return Err(Broken::Bad);
        }
        if !self.paired {
            let number = channel.number(&theirs, &value);
            self.confirmed(watch, &mut channel, &number)?;
            self.unconfirmed -= 1;
        }
        let resume = if let Some(resume) = self.resume {
            resume
        } else {
            let mut fresh = [0; 32];
            OsRng.try_fill_bytes(&mut fresh).map_err(|_| Broken::Lost)?;
            *self.resume.insert(key(&fresh))
        };
        wire::reply(
            &mut channel,
            &Reply::Welcome {
                manifest: self.payload.manifest.len() as u64,
                resume: wire::hex(&resume),
            },
        )?;
        let answered = self.answer(watch, &mut channel, &alive, end);
        if let Err(Broken::Stop(_)) = &answered {
            let _ = wire::reply(&mut channel, &Reply::Refused(Refusal::Cancelled));
        }
        answered
    }

    fn answer(
        &mut self,
        watch: &Watch,
        channel: &mut Channel,
        alive: super::channel::Alive<'_>,
        end: Instant,
    ) -> Result<(), Broken> {
        let idle = watch.transfer.limits.idle;
        let total = self.total();
        let mut since: Option<(Instant, u64)> = None;
        loop {
            // A device that goes quiet or away: the port stays open this long for its return.
            self.deadline = (Instant::now() + idle).min(end);
            match wire::read_ask(channel, idle, alive)? {
                Ask::Get { item, offset, len } => {
                    self.paired = true;
                    let manifest = item == MANIFEST;
                    let size = if manifest {
                        self.payload.manifest.len() as u64
                    } else {
                        let item = self.payload.list.items.get(item as usize);
                        item.ok_or(Broken::Bad)?.size
                    };
                    let last = offset.checked_add(len).ok_or(Broken::Bad)?;
                    if len == 0 || len > WINDOW || last > size {
                        return Err(Broken::Bad);
                    }
                    let mut at = offset;
                    while at < last {
                        let n = (last - at).min(PAYLOAD as u64);
                        let bytes = if manifest {
                            let from = usize::try_from(at).map_err(|_| Broken::Bad)?;
                            let to = usize::try_from(at + n).map_err(|_| Broken::Bad)?;
                            self.payload.manifest[from..to].to_vec()
                        } else {
                            // A file that changed or went since it was listed.
                            self.payload.sources[item as usize]
                                .read(at, n)
                                .map_err(|_| Broken::Stop(Failure::Disk))?
                        };
                        wire::data(channel, &bytes)?;
                        at += n;
                    }
                    if !manifest {
                        self.done = self.starts[item as usize] + last;
                        let (start, from) = *since.get_or_insert((Instant::now(), self.done - len));
                        watch.shared.set(Stage::Running {
                            done: self.done,
                            total,
                            seconds_left: seconds_left(start, self.done - from, total - self.done),
                        });
                    }
                }
                Ask::Done => {
                    watch.shared.set(Stage::Done {
                        cut: self.payload.list.cut,
                    });
                    return Ok(());
                }
                Ask::Cancel => return Err(Broken::Stop(Failure::Cancelled)),
                Ask::Hello { .. } | Ask::Reveal { .. } => return Err(Broken::Bad),
            }
        }
    }
}

/// How long `left` bytes take at the speed `moved` bytes took since `start`.
pub(super) fn seconds_left(start: Instant, moved: u64, left: u64) -> Option<u64> {
    let millis = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    if millis < 1000 || moved == 0 {
        return None;
    }
    Some(left.saturating_mul(millis) / moved / 1000)
}
