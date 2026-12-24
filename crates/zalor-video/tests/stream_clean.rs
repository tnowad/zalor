//! Cleaning a file far larger than what may be held in memory. Alone in its own test binary, so
//! that the process's memory is this test's.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use zalor_video::scrub::{CleanRead, plan_file};

const SIZE: u64 = 2 << 30;
const PLACE: &[u8] = b"+21.0278+105.8342/";

/// The most memory the process has had, in bytes.
fn peak() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        * 1024
}

fn boxed(kind: [u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len() + 8)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(body);
    out
}

#[test]
fn a_two_gigabyte_video_is_cleaned_in_little_memory() {
    // A sparse file: `ftyp`, a 2 GB `mdat` that takes no disk, and a header that says where.
    let mut file = tempfile();
    file.write_all(&boxed(*b"ftyp", b"isom\0\0\0\0isom"))
        .unwrap();
    let at = file.stream_position().unwrap();
    file.write_all(&1u32.to_be_bytes()).unwrap();
    file.write_all(b"mdat").unwrap();
    file.write_all(&SIZE.to_be_bytes()).unwrap();
    file.seek(SeekFrom::Start(at + SIZE)).unwrap();
    let moov = boxed(*b"moov", &boxed(*b"udta", &boxed(*b"\xa9xyz", PLACE)));
    file.write_all(&moov).unwrap();
    let len = at + SIZE + moov.len() as u64;

    let before = peak();
    let plan = Arc::new(plan_file(&mut file, len).unwrap().unwrap());
    file.rewind().unwrap();
    let mut read = CleanRead::new(file, plan, len);
    let mut buf = vec![0; 1 << 20];
    let (mut total, mut tail) = (0u64, Vec::new());
    loop {
        let n = read.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        total += n as u64;
        tail.extend_from_slice(&buf[..n]);
        tail.drain(..tail.len().saturating_sub(moov.len()));
    }
    assert_eq!(total, len);
    assert!(!tail.windows(PLACE.len()).any(|w| w == PLACE));
    assert!(tail.windows(4).any(|w| w == b"free"));
    let grown = peak() - before;
    assert!(grown < 32 << 20, "{grown} bytes more");
}

/// A file that is gone when the test ends, however it ends.
fn tempfile() -> File {
    let path = std::env::temp_dir().join(format!("zalor-stream-clean-{}", std::process::id()));
    let file = File::options()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    file
}
