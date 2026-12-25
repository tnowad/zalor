//! A connection both ends of which hold the same secret: Noise `NNpsk0` (snow), with every read
//! bounded in size and time.

use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};
use snow::{Builder, HandshakeState, TransportState};
use zalor_ui::move_api::Failure;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"zalor-move/1";
/// The longest message Noise allows.
const FRAME: usize = 65_535;
const TAG: usize = 16;
/// The most that fits in one message.
pub(super) const PAYLOAD: usize = 60_000;
/// How often a waiting read looks whether to give up.
const POLL: Duration = Duration::from_millis(100);

/// What a secret becomes as the pre-shared key.
pub(super) fn key(secret: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"zalor-move psk v1");
    hash.update(secret);
    hash.finalize().into()
}

/// What binds the connecting side to its value before it shows it.
pub(super) fn commitment(value: &[u8; 32]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"zalor-move commit");
    hash.update(value);
    hash.finalize().into()
}

/// Why a connection ended.
#[derive(Debug)]
pub(super) enum Broken {
    /// The network: trying again may work.
    Lost,
    /// Not our protocol, or not the secret.
    Bad,
    /// The caller's own reason to stop.
    Stop(Failure),
}

impl From<io::Error> for Broken {
    fn from(_: io::Error) -> Self {
        Self::Lost
    }
}

impl From<snow::Error> for Broken {
    fn from(_: snow::Error) -> Self {
        Self::Bad
    }
}

/// Whether to go on waiting.
pub(super) type Alive<'a> = &'a dyn Fn() -> Result<(), Failure>;

/// Reads exactly `buf`, giving up at `deadline` or when `alive` says so. A trickling other side
/// does not stretch the deadline.
fn read_all(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    alive: Alive<'_>,
) -> Result<(), Broken> {
    let mut at = 0;
    while at < buf.len() {
        alive().map_err(Broken::Stop)?;
        if Instant::now() >= deadline {
            return Err(Broken::Lost);
        }
        match stream.read(&mut buf[at..]) {
            Ok(0) => return Err(Broken::Lost),
            Ok(n) => at += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(Broken::Lost),
        }
    }
    Ok(())
}

fn read_frame(stream: &mut TcpStream, wait: Duration, alive: Alive<'_>) -> Result<Vec<u8>, Broken> {
    let deadline = Instant::now() + wait;
    let mut len = [0; 2];
    read_all(stream, &mut len, deadline, alive)?;
    let mut frame = vec![0; usize::from(u16::from_be_bytes(len))];
    read_all(stream, &mut frame, deadline, alive)?;
    Ok(frame)
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> Result<(), Broken> {
    let len = u16::try_from(frame.len()).map_err(|_| Broken::Bad)?;
    let mut bytes = Vec::with_capacity(2 + frame.len());
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(frame);
    stream.write_all(&bytes)?;
    Ok(())
}

fn builder(psk: &[u8; 32]) -> Result<Builder<'_>, Broken> {
    Ok(Builder::new(PATTERN.parse()?)
        .prologue(PROLOGUE)?
        .psk(0, psk)?)
}

pub(super) struct Channel {
    stream: TcpStream,
    noise: TransportState,
    /// The handshake's hash, which both ends have.
    hash: [u8; 32],
}

impl Channel {
    fn prepare(stream: &TcpStream) -> Result<(), Broken> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(POLL))?;
        stream.set_write_timeout(Some(Duration::from_secs(20)))?;
        stream.set_nodelay(true)?;
        Ok(())
    }

    fn done(stream: TcpStream, state: HandshakeState) -> Result<Self, Broken> {
        let hash = state
            .get_handshake_hash()
            .try_into()
            .map_err(|_| Broken::Bad)?;
        Ok(Self {
            stream,
            hash,
            noise: state.into_transport_mode()?,
        })
    }

    /// The side that connects.
    pub(super) fn connect(
        mut stream: TcpStream,
        psk: &[u8; 32],
        wait: Duration,
        alive: Alive<'_>,
    ) -> Result<Self, Broken> {
        Self::prepare(&stream)?;
        let mut state = builder(psk)?.build_initiator()?;
        let mut out = vec![0; FRAME];
        let n = state.write_message(&[], &mut out)?;
        write_frame(&mut stream, &out[..n])?;
        let answer = read_frame(&mut stream, wait, alive)?;
        state.read_message(&answer, &mut out)?;
        Self::done(stream, state)
    }

    /// The side that listens. The other end has proved nothing until its first message opens: a
    /// recording of an earlier one gets an answer and can say no more.
    pub(super) fn accept(
        mut stream: TcpStream,
        psk: &[u8; 32],
        wait: Duration,
        alive: Alive<'_>,
    ) -> Result<Self, Broken> {
        Self::prepare(&stream)?;
        let mut state = builder(psk)?.build_responder()?;
        let mut out = vec![0; FRAME];
        let first = read_frame(&mut stream, wait, alive)?;
        state.read_message(&first, &mut out)?;
        let n = state.write_message(&[], &mut out)?;
        write_frame(&mut stream, &out[..n])?;
        Self::done(stream, state)
    }

    /// Six digits, the same on both ends only when nobody sits between. The handshake alone
    /// would not do: who answers it can try keys until two handshakes show the same digits. So
    /// each end also draws a value, and neither can choose its own after seeing the other's:
    /// the connecting side commits to its value before the listening side shows its own, and
    /// shows it only after.
    pub(super) fn number(&self, connecting: &[u8; 32], listening: &[u8; 32]) -> String {
        let mut digest = Sha256::new();
        digest.update(b"zalor-move sas");
        digest.update(self.hash);
        digest.update(connecting);
        digest.update(listening);
        let digest = digest.finalize();
        let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
        format!("{n:06}")
    }

    pub(super) fn send(&mut self, plain: &[u8]) -> Result<(), Broken> {
        let mut out = vec![0; plain.len() + TAG];
        let n = self.noise.write_message(plain, &mut out)?;
        write_frame(&mut self.stream, &out[..n])
    }

    pub(super) fn receive(&mut self, wait: Duration, alive: Alive<'_>) -> Result<Vec<u8>, Broken> {
        let frame = read_frame(&mut self.stream, wait, alive)?;
        let mut out = vec![0; frame.len()];
        let n = self.noise.read_message(&frame, &mut out)?;
        out.truncate(n);
        Ok(out)
    }
}
