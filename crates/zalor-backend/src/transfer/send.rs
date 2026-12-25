//! The sending side: a port that is open only while the move runs, one device at a time.

use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore as _};
use zalor_model::QrImage;
use zalor_ui::move_api::{Failure, SendOptions, Stage};

use super::channel::{Broken, Channel, PAYLOAD, key};
use super::code::{Code, SECRET};
use super::payload::{self, Payload};
use super::wire::{self, Ask, MANIFEST, Refusal, Reply, VERSION, WINDOW};
use super::{Watch, local_address, reachable};

/// How long a connection has to show it holds the secret.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// Connections that did not: after this many the port closes.
const MAX_BAD: u32 = 20;
/// How often a device that waits for the user's answer hears from here.
const WAIT_EVERY: Duration = Duration::from_millis(500);

/// What lasts from one connection to the next.
struct Host {
    payload: Payload,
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
    bad: u32,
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
        starts,
        code: text,
        qr: Arc::new(picture.ok_or(Failure::NoNetwork)?),
        psk: key(&code.secret),
        resume: None,
        paired: false,
        done: 0,
        bad: 0,
        deadline: Instant::now() + limits.pairing,
    };
    loop {
        watch.check()?;
        let now = Instant::now();
        if now >= host.deadline || now >= end {
            return Err(Failure::Expired);
        }
        watch.shared.set(host.waiting(now));
        match listener.accept() {
            Ok((stream, peer)) if reachable(peer.ip(), transfer.loopback) => {
                match host.serve(watch, stream, end) {
                    Ok(()) => return Ok(()),
                    Err(Broken::Stop(failure)) => return Err(failure),
                    Err(Broken::Lost) => {}
                    Err(Broken::Bad) => {
                        host.bad += 1;
                        if host.bad >= MAX_BAD {
                            return Err(Failure::Busy);
                        }
                    }
                }
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

impl Host {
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
    fn confirmed(&mut self, watch: &Watch, channel: &mut Channel) -> Result<(), Broken> {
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
                number: channel.number.clone(),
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
        let Ask::Hello { version, uid } = wire::read_ask(&mut channel, HANDSHAKE, &alive)? else {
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
        if !self.paired {
            self.confirmed(watch, &mut channel)?;
        }
        let resume = match self.resume {
            Some(resume) => resume,
            None => {
                let mut fresh = [0; 32];
                OsRng.try_fill_bytes(&mut fresh).map_err(|_| Broken::Lost)?;
                *self.resume.insert(key(&fresh))
            }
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
                        let (start, from) =
                            *since.get_or_insert((Instant::now(), self.done - len));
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
                Ask::Hello { .. } => return Err(Broken::Bad),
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
