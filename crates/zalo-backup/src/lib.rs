//! Zalo PC backup (`ZDB4.0`) decryption.
//!
//! Ported from `native/addons/db-cross-v4` in zalo-for-linux, minus the
//! N-API layer. Container layout after AES-256-CBC decryption:
//!
//! ```text
//! "ZDB4.0" | 8 reserved | u32be file_count | { u32be name_len | name | u32be size }* | XZ/LZMA payload
//! ```
//! The decompressed payload is the concatenation of all files in TOC order.

mod bounded;
pub use bounded::memory_budget;
mod crypto;
pub mod messages;
pub mod sqlite;

use std::fs;
use std::path::{Path, PathBuf};

pub use crypto::derive_key_v2;

const MAGIC: &[u8; 6] = b"ZDB4.0";
const TOC_OFFSET: usize = 14;
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const XZ_MAGIC: &[u8; 6] = b"\xFD7zXZ\x00";
const XZ_FOOTER: &[u8; 2] = b"YZ";

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("ciphertext is too small or not AES block aligned")]
    BadCiphertext,
    #[error("wrong key or not a ZDB4.0 backup (magic header mismatch)")]
    BadMagic,
    #[error("container truncated: {0}")]
    Truncated(&'static str),
    #[error("failed to decompress LZMA/XZ payload")]
    Decompress,
    #[error("unsafe file name in container: {0:?}")]
    UnsafeName(String),
    #[error("no SQLite database found in backup")]
    NoDatabase,
    /// It is read in memory: `size` bytes of it, where `limit` can be taken now.
    #[error("the backup is too large for this device's free memory")]
    TooLarge { size: u64, limit: u64 },
}

/// One file stored in a backup container.
#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub data: Vec<u8>,
}

// The data is the user's message database.
zalo_redact::redacted_debug!(struct Entry { name });

impl Entry {
    pub fn is_sqlite(&self) -> bool {
        self.data.starts_with(SQLITE_MAGIC)
    }
}

/// Decrypts and unpacks a backup held in memory.
pub fn decrypt(ciphertext: &[u8], private_key: &str) -> Result<Vec<Entry>, BackupError> {
    decrypt_within(ciphertext, private_key, memory_budget())
}

/// [`decrypt`] that unpacks no more than `limit` bytes.
fn decrypt_within(
    ciphertext: &[u8],
    private_key: &str,
    limit: u64,
) -> Result<Vec<Entry>, BackupError> {
    let pt = decrypt_container(ciphertext, &derive_key_v2(private_key))?;
    unpack(&pt, limit)
}

/// Decrypts `input` and writes every contained file into `out_dir`.
/// `progress` is called with each file name after it is written.
pub fn decrypt_to_dir(
    input: &Path,
    out_dir: &Path,
    private_key: &str,
    mut progress: impl FnMut(&str),
) -> Result<Vec<PathBuf>, BackupError> {
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| BackupError::Io { path, source }
    };
    let ct = fs::read(input).map_err(io(input))?;
    let entries = decrypt(&ct, private_key)?;
    if !entries.iter().any(|e| has_db_ext(&e.name) && e.is_sqlite()) {
        return Err(BackupError::NoDatabase);
    }
    create_private_dir(out_dir).map_err(io(out_dir))?;
    let mut written = Vec::with_capacity(entries.len());
    for e in &entries {
        let path = out_dir.join(&e.name);
        write_private(&path, &e.data).map_err(io(&path))?;
        progress(&e.name);
        written.push(path);
    }
    Ok(written)
}

/// What comes out of a backup is messages in the clear: folders made for it are this user's
/// only. One that exists keeps its rights.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Writes a new file of this user's in place of what is at `path`; a link there is replaced,
/// not followed.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

/// Packs `entries` into a ZDB4.0 container encrypted with `private_key`, the way Zalo PC writes
/// them (single-stream CBC). For tests and tools: the app only reads backups.
pub fn build(entries: &[Entry], private_key: &str) -> Vec<u8> {
    use aes::Aes256;
    use cbc::cipher::{BlockModeEncrypt, KeyIvInit};

    let mut payload = Vec::new();
    for e in entries {
        payload.extend_from_slice(&e.data);
    }
    let mut xz = Vec::new();
    // Compressing an in-memory slice into a Vec cannot fail.
    lzma_rs::xz_compress(&mut &payload[..], &mut xz).expect("xz compress to memory");
    let be = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes();
    let mut pt = MAGIC.to_vec();
    pt.extend_from_slice(&[0u8; 8]);
    pt.extend_from_slice(&be(entries.len()));
    for e in entries {
        pt.extend_from_slice(&be(e.name.len()));
        pt.extend_from_slice(e.name.as_bytes());
        pt.extend_from_slice(&be(e.data.len()));
    }
    pt.extend_from_slice(&xz);
    while pt.len() < 32 || !pt.len().is_multiple_of(16) {
        pt.push(0xAB);
    }
    let key = derive_key_v2(private_key);
    let mut enc = cbc::Encryptor::<Aes256>::new((&key).into(), (&[0u8; 16]).into());
    for b in pt.as_chunks_mut::<16>().0 {
        enc.encrypt_block(b.into());
    }
    pt
}

fn has_db_ext(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("db"))
}

/// Zalo writes backups with a few framing variants (optional 4-byte prefix or
/// trailer, chunked or single-stream CBC). Try each until the magic matches.
fn decrypt_container(ct: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, BackupError> {
    let n = ct.len();
    if n < 16 {
        return Err(BackupError::BadCiphertext);
    }
    let mut spans = Vec::new();
    if n.is_multiple_of(16) {
        spans.push(0..n);
    }
    if n > 4 && (n - 4).is_multiple_of(16) {
        spans.push(4..n);
        spans.push(0..n - 4);
    }
    if spans.is_empty() {
        return Err(BackupError::BadCiphertext);
    }
    for span in spans {
        let slice = &ct[span];
        let candidates = [
            crypto::decrypt_nopad_chunked(slice, key),
            crypto::decrypt_nopad(slice, key, &[0u8; 16]),
        ];
        if let Some(pt) = candidates
            .into_iter()
            .flatten()
            .find(|p| p.starts_with(MAGIC))
        {
            return Ok(pt);
        }
    }
    Err(BackupError::BadMagic)
}

fn unpack(pt: &[u8], limit: u64) -> Result<Vec<Entry>, BackupError> {
    let mut cur = Cursor {
        buf: pt,
        pos: TOC_OFFSET,
    };
    let count = cur.u32_be().ok_or(BackupError::Truncated("file count"))? as usize;

    let mut toc = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let len = cur.u32_be().ok_or(BackupError::Truncated("name length"))? as usize;
        let raw = cur.bytes(len).ok_or(BackupError::Truncated("name"))?;
        let size = cur.u32_be().ok_or(BackupError::Truncated("file size"))? as usize;
        toc.push((sanitize(&String::from_utf8_lossy(raw))?, size));
    }

    // Refused before unpacking, from what the table of contents says.
    let total: u64 = toc.iter().map(|(_, size)| *size as u64).sum();
    let too_large = BackupError::TooLarge { size: total, limit };
    if total > limit {
        return Err(too_large);
    }
    let mut payload = Vec::new();
    // In one piece: growing would take the old and the new copy at once.
    if usize::try_from(total).map_or(true, |n| payload.try_reserve_exact(n).is_err()) {
        return Err(too_large);
    }
    // The decoder panics on some damaged streams.
    let mut payload = zalo_redact::catching(move || decompress(&pt[cur.pos..], payload, limit))
        .unwrap_or(Err(BackupError::Decompress))?;
    if (payload.len() as u64) < total {
        return Err(BackupError::Truncated("payload"));
    }
    // Cut from the end, so that no file is held twice.
    payload.truncate(usize::try_from(total).unwrap_or(usize::MAX));
    let mut entries: Vec<Entry> = toc
        .into_iter()
        .rev()
        .map(|(name, size)| {
            let data = payload.split_off(payload.len() - size);
            payload.shrink_to_fit();
            Entry { name, data }
        })
        .collect();
    entries.reverse();
    Ok(entries)
}

/// Reject names that could escape the output directory.
fn sanitize(name: &str) -> Result<String, BackupError> {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .map(str::to_owned)
        .ok_or_else(|| BackupError::UnsafeName(name.to_owned()))
}

fn decompress(data: &[u8], mut out: Vec<u8>, budget: u64) -> Result<Vec<u8>, BackupError> {
    if data.starts_with(XZ_MAGIC) {
        // Zalo pads after the XZ footer with random bytes; cut at the last "YZ".
        let end = data
            .windows(2)
            .rposition(|w| w == XZ_FOOTER)
            .map_or(data.len(), |p| p + 2);
        if bounded::xz(&data[..end], &mut out, budget) {
            return Ok(out);
        }
        out.clear();
    }
    let unpadded = strip_pkcs7(data);
    if bounded::lzma(unpadded, &mut out, budget) {
        return Ok(out);
    }
    out.clear();
    if bounded::xz(unpadded, &mut out, budget) {
        return Ok(out);
    }
    Err(BackupError::Decompress)
}

fn strip_pkcs7(buf: &[u8]) -> &[u8] {
    match buf.last() {
        Some(&p) if (1..=16).contains(&p) => {
            let p = p as usize;
            if buf.len() >= p && buf[buf.len() - p..].iter().all(|&b| b as usize == p) {
                &buf[..buf.len() - p]
            } else {
                buf
            }
        }
        _ => buf,
    }
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let s = self.buf.get(self.pos..self.pos.checked_add(len)?)?;
        self.pos += len;
        Some(s)
    }

    fn u32_be(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(4)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn what_a_backup_is_decrypted_into_is_closed_to_others() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o077;
        let root = std::env::temp_dir().join(format!("zalo-backup-rights-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let input = root.join("in.zdb");
        let mut data = SQLITE_MAGIC.to_vec();
        data.extend_from_slice(b"made up");
        let entry = Entry {
            name: "a.db".to_owned(),
            data,
        };
        fs::write(&input, build(&[entry], "key")).unwrap();
        // A link planted where a file goes is replaced, and what it points at is left alone.
        let out = root.join("out");
        let elsewhere = root.join("elsewhere");
        fs::write(&elsewhere, "mine").unwrap();
        fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink(&elsewhere, out.join("a.db")).unwrap();
        let written = decrypt_to_dir(&input, &out, "key", |_| {}).unwrap();
        assert_eq!(mode(&written[0]), 0);
        assert_eq!(fs::read(&elsewhere).unwrap(), b"mine");
        let fresh = root.join("fresh/deeper");
        decrypt_to_dir(&input, &fresh, "key", |_| {}).unwrap();
        assert_eq!(mode(&fresh), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sanitize_rejects_traversal() {
        assert_eq!(sanitize("../../etc/passwd").unwrap(), "passwd");
        assert!(sanitize("..").is_err());
        assert!(sanitize("").is_err());
    }

    #[test]
    fn a_backup_over_the_memory_limit_is_refused_and_one_at_it_is_read() {
        let entry = |name: &str, len: usize| Entry {
            name: name.to_owned(),
            data: vec![b'x'; len],
        };
        let packed = build(&[entry("a.db", 4000), entry("b.db", 3000)], "key");
        let read = decrypt_within(&packed, "key", 7000).unwrap();
        let sizes: Vec<_> = read
            .iter()
            .map(|e| (e.name.as_str(), e.data.len()))
            .collect();
        assert_eq!(sizes, [("a.db", 4000), ("b.db", 3000)]);
        assert!(matches!(
            decrypt_within(&packed, "key", 6999),
            Err(BackupError::TooLarge {
                size: 7000,
                limit: 6999
            })
        ));
    }

    #[test]
    fn short_or_misaligned_input_is_rejected() {
        assert!(matches!(
            decrypt(&[0; 8], "k"),
            Err(BackupError::BadCiphertext)
        ));
        assert!(matches!(
            decrypt(&[0; 17], "k"),
            Err(BackupError::BadCiphertext)
        ));
    }

    /// Build a container the way Zalo does, encrypt it, and decrypt it back.
    #[test]
    fn roundtrip_single_and_chunked() {
        use aes::Aes256;
        use cbc::cipher::{BlockModeEncrypt, KeyIvInit};

        let files: [(&str, Vec<u8>); 2] = [
            ("msg.db", [SQLITE_MAGIC.as_slice(), &[7u8; 100]].concat()),
            ("notes.txt", b"hello".to_vec()),
        ];
        let mut payload = Vec::new();
        for (_, d) in &files {
            payload.extend_from_slice(d);
        }
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut &payload[..], &mut xz).unwrap();

        let mut pt = MAGIC.to_vec();
        pt.extend_from_slice(&[0u8; 8]);
        pt.extend_from_slice(&(files.len() as u32).to_be_bytes());
        for (n, d) in &files {
            pt.extend_from_slice(&(n.len() as u32).to_be_bytes());
            pt.extend_from_slice(n.as_bytes());
            pt.extend_from_slice(&(d.len() as u32).to_be_bytes());
        }
        pt.extend_from_slice(&xz);
        // Trailing junk after the XZ stream, like Zalo writes. Make it span
        // more than one 64 KiB chunk so chunked and single-stream CBC differ.
        while pt.len() <= 0x10000 || !pt.len().is_multiple_of(16) {
            pt.push(0xAB);
        }

        let key = derive_key_v2("secretkey");
        let encrypt = |chunk: &[u8]| {
            let mut buf = chunk.to_vec();
            let mut enc = cbc::Encryptor::<Aes256>::new((&key).into(), (&[0u8; 16]).into());
            for b in buf.as_chunks_mut::<16>().0 {
                enc.encrypt_block(b.into());
            }
            buf
        };

        let single = encrypt(&pt);
        let chunked: Vec<u8> = pt.chunks(0x10000).flat_map(encrypt).collect();
        assert_ne!(single, chunked);
        let mut prefixed = vec![0u8; 4];
        prefixed.extend_from_slice(&single);

        for ct in [single, chunked, prefixed] {
            let out = decrypt(&ct, "SECRETKEY").unwrap();
            assert_eq!(out.len(), 2);
            assert_eq!(out[0].name, "msg.db");
            assert!(out[0].is_sqlite());
            assert_eq!(out[1].data, b"hello");
        }
    }

    #[test]
    fn debug_of_an_entry_leaves_the_file_out() {
        let e = Entry {
            name: "msg.db".into(),
            data: b"secret".to_vec(),
        };
        assert!(!format!("{e:?}").contains("115, 101, 99"));
    }

    #[test]
    fn wrong_key_reports_bad_magic() {
        assert!(matches!(decrypt(&[0; 64], "k"), Err(BackupError::BadMagic)));
    }

    #[test]
    fn mangled_containers_and_databases_never_panic() {
        let entry = |data: &[u8]| Entry {
            name: "msg.db".into(),
            data: data.to_vec(),
        };
        let key = derive_key_v2("k");
        let good = build(&[entry(b"hello hello hello")], "k");
        let plain = decrypt_container(&good, &key).unwrap();
        let db: &[u8] = include_bytes!("../tests/fixtures/msg.db");
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |below: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % below as u64).unwrap()
        };
        for end in 0..plain.len() {
            let _ = unpack(&plain[..end], 1 << 20);
        }
        for _ in 0..3000 {
            let mut bad = plain.clone();
            for _ in 0..=next(3) {
                let at = next(bad.len());
                bad[at] = next(256) as u8;
            }
            let _ = unpack(&bad, 1 << 20);
        }
        for _ in 0..600 {
            let mut bad = db[..db.len() - next(2) * next(db.len())].to_vec();
            for _ in 0..=next(6) {
                let at = next(bad.len().max(1));
                if let Some(b) = bad.get_mut(at) {
                    *b = next(256) as u8;
                }
            }
            if let Ok(opened) = sqlite::Database::open(&bad) {
                for table in opened.tables().unwrap_or_default() {
                    let _ = opened.rows(&table);
                }
            }
        }
    }

    #[test]
    fn damaged_containers_are_refused_without_a_panic() {
        let entries = [Entry {
            name: "msg.db".into(),
            data: (0..3000_u32).map(|i| (i % 251) as u8).collect(),
        }];
        let ct = build(&entries, "k");
        let pt = decrypt_container(&ct, &derive_key_v2("k")).unwrap();
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            usize::try_from(x % n as u64).unwrap()
        };
        for round in 0..3000 {
            let mut data = pt.clone();
            for _ in 0..=next(6) {
                // Past the magic, mostly near the table of contents and the stream headers.
                let at = TOC_OFFSET
                    + next(if round % 2 == 0 {
                        80
                    } else {
                        data.len() - TOC_OFFSET
                    });
                data[at] = next(256) as u8;
            }
            if round % 5 == 0 {
                data.truncate(TOC_OFFSET + next(data.len() - TOC_OFFSET));
            }
            let _ = unpack(&data, 1 << 20);
        }
    }
}
