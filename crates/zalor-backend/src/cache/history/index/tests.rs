use std::path::{Path, PathBuf};

use zalor_model::search_syntax::Kind;
use zalor_model::{HistoryOp, MsgId, Reactions, Timestamp};

use super::*;

fn conv(n: u32) -> ConvId {
    ConvId::new(format!("u:{n}"))
}

fn put(conv: &ConvId, id: u64, text: &str, ttl: i64) -> HistoryOp {
    HistoryOp::Put {
        conv: conv.clone(),
        message: Box::new(IncomingMessage {
            server_id: MsgId::new(id.to_string()),
            local_id: None,
            sender: UserId::new((id % 3).to_string()),
            ts: Timestamp(i64::try_from(id).unwrap() * 10),
            body: MessageBody::Text(text.into()),
            reactions: Reactions::default(),
        }),
        ttl,
        plain: false,
    }
}

fn open(dir: &Path) -> History {
    History::open(dir, "me").unwrap()
}

fn run(history: &History, words: &str, filter: &Filter, now: i64) -> Searched {
    let query = Query::new(words).unwrap_or_else(Query::everything);
    let wanted = Wanted {
        query: &query,
        filter,
        limit: 20,
        now,
        phrase: None,
        all: false,
    };
    history.search(&wanted, &mut || Ok(())).unwrap()
}

fn found(history: &History, words: &str) -> Vec<String> {
    run(history, words, &Filter::default(), 0)
        .hits
        .into_iter()
        .map(|m| m.message.body.preview_text())
        .collect()
}

fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(files(&entry.path(), extension));
        } else if entry.path().extension().is_some_and(|x| x == extension) {
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

/// Whether the signature beside the only segment could hold `word`.
fn signed(dir: &Path, word: &str) -> bool {
    let [file] = &files(dir, "idx")[..] else {
        panic!("one signature");
    };
    let signature = Signature::decode(&fs::read(file).unwrap()).unwrap();
    word_groups(word).iter().all(|&h| signature.may_hold(h))
}

#[test]
fn signatures_are_made_by_a_search_hold_no_text_and_are_private() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    history
        .apply(&[put(&conv(1), 1, "Báo cáo tháng mười hai", 0)])
        .unwrap();
    assert!(files(dir.path(), "idx").is_empty());
    assert_eq!(found(&history, "bao cao"), ["Báo cáo tháng mười hai"]);
    let [file] = &files(dir.path(), "idx")[..] else {
        panic!("one signature");
    };
    let bytes = fs::read(file).unwrap();
    for word in ["Báo", "bao", "thang", "tháng"] {
        assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(signed(dir.path(), "thang") && !signed(dir.path(), "xylophone"));
    // Another account has nothing of it.
    let other = History::open(dir.path(), "other").unwrap();
    assert!(found(&other, "bao cao").is_empty());
}

#[test]
fn what_was_recalled_deleted_or_expired_is_not_found_and_leaves_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    let c = conv(1);
    history
        .apply(&[
            put(&c, 1, "recalledword", 0),
            put(&c, 2, "deletedword", 0),
            put(&c, 3, "vanishedword", 5),
            put(&c, 4, "keptword", 0),
        ])
        .unwrap();
    assert_eq!(history.build_index(&mut || Ok(())).unwrap(), 1);
    assert!(signed(dir.path(), "recalledword") && signed(dir.path(), "deletedword"));
    history
        .apply(&[
            HistoryOp::Recall {
                conv: c.clone(),
                msg: MsgId::new("1"),
            },
            HistoryOp::Delete {
                conv: c.clone(),
                msg: MsgId::new("2"),
            },
        ])
        .unwrap();
    // Gone before anything searches again.
    assert!(files(dir.path(), "idx").is_empty());
    for gone in ["recalledword", "deletedword"] {
        assert!(found(&history, gone).is_empty(), "{gone}");
    }
    assert!(!signed(dir.path(), "recalledword") && !signed(dir.path(), "deletedword"));
    // Its time has run out, whether or not it was removed from the disk yet.
    assert!(
        run(&history, "vanishedword", &Filter::default(), 1_000)
            .hits
            .is_empty()
    );
    let _ = history
        .enforce(super::super::Limits::default(), 1_000)
        .unwrap();
    assert!(files(dir.path(), "idx").is_empty());
    assert_eq!(found(&history, "keptword"), ["keptword"]);
    assert!(!signed(dir.path(), "vanishedword"));
    history
        .apply(&[HistoryOp::DropChat {
            conv: c,
            up_to: Timestamp(1_000),
        }])
        .unwrap();
    assert!(files(dir.path(), "idx").is_empty());
    assert!(found(&history, "keptword").is_empty());
}

#[test]
fn a_hidden_chat_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    history
        .apply(&[
            put(&conv(1), 1, "secret", 0),
            put(&conv(2), 2, "secret too", 0),
        ])
        .unwrap();
    let filter = Filter {
        exclude: vec![conv(1)],
        ..Filter::default()
    };
    let found = run(&history, "secret", &filter, 0);
    assert_eq!(found.hits.len(), 1);
    assert_eq!((found.hits[0].conv.clone(), found.chats), (conv(2), 1));
}

#[test]
fn a_damaged_or_outdated_signature_is_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    history.apply(&[put(&conv(1), 1, "first", 0)]).unwrap();
    assert_eq!(found(&history, "first").len(), 1);
    let file = files(dir.path(), "idx").remove(0);
    for damage in [
        &b""[..],
        b"zix1 garbage that is long enough to look like one......",
        &[0; 90],
    ] {
        fs::write(&file, damage).unwrap();
        assert_eq!(found(&history, "first").len(), 1);
        assert!(signed(dir.path(), "first"));
    }
    // One bit of the filter turned over: the checksum says so.
    let mut bytes = fs::read(&file).unwrap();
    bytes[HEADER] ^= 1;
    assert!(Signature::decode(&bytes).is_none());
    // A message appended: the segment is longer than what was signed.
    history.apply(&[put(&conv(1), 2, "second", 0)]).unwrap();
    assert_eq!(found(&history, "second"), ["second"]);
    // A link put where the signature goes is not written through.
    #[cfg(unix)]
    {
        let target = dir.path().join("target");
        fs::write(&target, "kept").unwrap();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        assert_eq!(found(&history, "first").len(), 1);
        assert_eq!(fs::read_to_string(&target).unwrap(), "kept");
    }
}

/// Fixed seed: whatever is asked, the signatures leave out no match.
#[test]
fn the_index_finds_what_reading_everything_finds() {
    const WORDS: &[&str] = &[
        "Đà",
        "Nẵng",
        "Na\u{306}\u{303}ng",
        "báo",
        "cáo",
        "bao",
        "đi",
        "học",
        "Hà",
        "Nội",
        "an",
        "a",
        "meeting",
        "https://x.vn/y",
        "123",
        "ơ",
    ];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut below = move |n: usize| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        usize::try_from(state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40).unwrap() % n
    };
    let dir = tempfile::tempdir().unwrap();
    let history = open(dir.path());
    let ops: Vec<HistoryOp> = (1..=3_000)
        .map(|id| {
            let n = 1 + below(4);
            let text: Vec<&str> = (0..n).map(|_| WORDS[below(WORDS.len())]).collect();
            put(
                &conv(u32::try_from(below(3)).unwrap()),
                id,
                &text.join(" "),
                0,
            )
        })
        .collect();
    history.apply(&ops).unwrap();
    let queries = [
        "da", "đà", "nang", "bao cao", "báo", "hanoi", "dihoc", "bafo", "meetings", "a", "ơ",
        "zzz", "x.vn", "noij",
    ];
    let filters = [
        Filter::default(),
        Filter {
            senders: Some(vec![UserId::new("1")]),
            ..Filter::default()
        },
        Filter {
            kind: Some(Kind::Link),
            ..Filter::default()
        },
        Filter {
            from: Some(Timestamp(5_000)),
            to: Some(Timestamp(20_000)),
            ..Filter::default()
        },
    ];
    for words in queries {
        for filter in &filters {
            let query = Query::new(words).unwrap();
            let wanted = Wanted {
                query: &query,
                filter,
                limit: 100_000,
                now: 0,
                phrase: None,
                all: true,
            };
            let mut all = Vec::new();
            let _ = history
                .scan(0, |c, m, _| {
                    if score(&wanted, c, m).is_some() {
                        all.push(m.server_id.clone());
                    }
                })
                .unwrap();
            let mut got: Vec<MsgId> = history
                .search(&wanted, &mut || Ok(()))
                .unwrap()
                .hits
                .into_iter()
                .map(|m| m.message.server_id)
                .collect();
            all.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            got.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            assert_eq!(got, all, "{words} {filter:?}");
            // Stopping early gives the newest of them, marks first.
            let few = run(&history, words, filter, 0);
            assert_eq!(few.hits.len(), all.len().min(20), "{words} {filter:?}");
        }
    }
}

/// How large and how fast with a million messages:
/// `cargo test --release -p zalor-backend measure_a_million -- --ignored --nocapture`
/// (`ZALOR_SEARCH_BENCH_DIR` to keep the history off a small temporary disk).
#[test]
#[ignore = "a measurement"]
#[expect(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "one measurement after another, printed"
)]
fn measure_a_million() {
    use std::time::Instant;

    const CHATS: u32 = 200;
    let total: u64 = std::env::var("ZALOR_SEARCH_BENCH_MESSAGES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000_000);
    let onsets = [
        "", "b", "c", "ch", "d", "đ", "g", "gi", "h", "kh", "l", "m", "n", "ng", "nh", "ph", "qu",
        "s", "t", "th", "tr", "v", "x",
    ];
    let rimes = [
        "a", "à", "á", "ai", "ái", "an", "àn", "anh", "ánh", "ao", "e", "è", "em", "ên", "i", "í",
        "in", "inh", "o", "ó", "oi", "ói", "ông", "ống", "ơ", "ờ", "ơi", "ợi", "u", "ú", "ung",
        "uôn", "ưa", "ương", "ường", "iên", "iệt",
    ];
    let syllables: Vec<String> = onsets
        .iter()
        .flat_map(|o| rimes.iter().map(move |r| format!("{o}{r}")))
        .collect();
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut below = move |n: u64| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        (state.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) % n
    };
    let base =
        std::env::var_os("ZALOR_SEARCH_BENCH_DIR").map_or_else(std::env::temp_dir, Into::into);
    let dir = tempfile::tempdir_in(base).unwrap();
    let history = open(dir.path());
    let per_chat = total / u64::from(CHATS);
    let start = Instant::now();
    for chat in 0..CHATS {
        let ops: Vec<HistoryOp> = (0..per_chat)
            .map(|i| {
                // Chats overlap in time, as real ones do.
                let id = i * u64::from(CHATS) + u64::from(chat) + 1;
                let words: Vec<&str> = (0..2 + below(12))
                    .map(|_| {
                        // Common words are far more common than rare ones.
                        let max = 1 + below(syllables.len() as u64);
                        syllables[usize::try_from(below(max)).unwrap()].as_str()
                    })
                    .collect();
                let mut text = words.join(" ");
                if id % 200_000 == 7 {
                    text.push_str(" xylophone");
                }
                put(&conv(chat), id, &text, 0)
            })
            .collect();
        history.apply(&ops).unwrap();
    }
    println!("written in {:.1?}", start.elapsed());
    // ZALOR_SEARCH_BENCH_SEALED=1: the same, encrypted.
    let sealed = std::env::var_os("ZALOR_SEARCH_BENCH_SEALED").is_some();
    let (history, seg, idx) = if sealed {
        let key = zalo_client::at_rest::DataKey::new([7; 32]);
        zalo_client::at_rest::set_key(dir.path(), "me", Some(key));
        let history = open(dir.path());
        let start = Instant::now();
        history.encrypt_all(&mut || Ok(())).unwrap();
        println!("changed over in {:.1?}", start.elapsed());
        (history, "sseg", "sidx")
    } else {
        (history, "seg", "idx")
    };
    let start = Instant::now();
    for chat in 0..CHATS {
        history.page(&conv(chat), None, 50, 0).unwrap();
    }
    println!("newest page of {CHATS} chats in {:.2?}", start.elapsed());
    let start = Instant::now();
    let mut before = None;
    for _ in 0..100 {
        let page = history.page(&conv(1), before.as_ref(), 50, 0).unwrap();
        before = page.messages.first().map(|m| m.server_id.clone());
    }
    println!("100 pages back in {:.2?}", start.elapsed());
    let start = Instant::now();
    for i in 0..200 {
        let chat = i % 20;
        let id = total + u64::from(CHATS) + u64::from(i);
        history
            .apply(&[put(&conv(chat), id, "a burst", 0)])
            .unwrap();
    }
    println!("200 messages one by one in {:.2?}", start.elapsed());
    let size = |ext| -> u64 {
        files(dir.path(), ext)
            .iter()
            .map(|f| fs::metadata(f).unwrap().len())
            .sum()
    };
    println!(
        "{total} messages: {} segments, {} MB",
        files(dir.path(), seg).len(),
        size(seg) >> 20
    );
    let start = Instant::now();
    let made = history.build_index(&mut || Ok(())).unwrap();
    println!(
        "index of {made} segments built in {:.2?}, {} KiB ({:.1}% of the history)",
        start.elapsed(),
        size(idx) >> 10,
        size(idx) as f64 * 100.0 / size(seg) as f64
    );
    let start = Instant::now();
    let mut count = 0_u64;
    let query = Query::new("xylophone").unwrap();
    let _ = history
        .scan(0, |_, m, _| {
            count += u64::from(searchable_text(&m.body).is_some_and(|t| query.score(&t).is_some()));
        })
        .unwrap();
    println!(
        "reading everything, as before: {:.2?} ({count} found)",
        start.elapsed()
    );
    let time = |name: &str, words: &str, filter: &Filter, limit: usize| {
        let query = Query::new(words).unwrap_or_else(Query::everything);
        let wanted = Wanted {
            query: &query,
            filter,
            limit,
            now: 0,
            phrase: None,
            all: false,
        };
        let start = Instant::now();
        let found = history.search(&wanted, &mut || Ok(())).unwrap();
        println!(
            "{name:28} {words:16} {:>9.2?}  {} hits{}",
            start.elapsed(),
            found.hits.len(),
            if found.more { "+" } else { "" }
        );
    };
    let all = Filter::default();
    time("common word", "an", &all, 100);
    time("two words", "anh em", &all, 100);
    time("with marks", "ánh", &all, 100);
    time("rare word", "xylophone", &all, 100);
    time("rare syllable", "nghiệt", &all, 100);
    time("not there", "qwertyuiop", &all, 100);
    time("telex left behind", "tieesng", &all, 100);
    time(
        "from a person",
        "an",
        &Filter {
            senders: Some(vec![UserId::new("1")]),
            ..Filter::default()
        },
        100,
    );
    time(
        "links only",
        "",
        &Filter {
            kind: Some(Kind::Link),
            ..Filter::default()
        },
        100,
    );
    let one = Filter {
        conv: Some(conv(3)),
        ..Filter::default()
    };
    time("in one chat", "an", &one, 2_000);
    time("in one chat, not there", "qwertyuiop", &one, 2_000);
}
