use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use meolli_relay::{
    End, IncomingRecord, Link, Origin, Pager, PairMode, Record, RelayError, RelayResult, Status,
    StorePair, Version, Wait,
};
use tempfile::TempDir;

const PAGER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MEOLLI: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccc";

struct Fixture {
    dir: TempDir,
    binary: PathBuf,
    stores: StorePair,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("meolli pager ")
            .tempdir()
            .unwrap();
        let binary = dir.path().join(format!("pager{}", env::consts::EXE_SUFFIX));
        let compiler = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pager.rs");
        let result = Command::new(compiler)
            .args(["--edition", "2024", "-o"])
            .arg(&binary)
            .arg(source)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let stores = StorePair {
            pager: PAGER.parse().unwrap(),
            meolli: MEOLLI.parse().unwrap(),
        };
        Self {
            dir,
            binary,
            stores,
        }
    }

    fn pager(&self, mode: &str) -> Pager {
        Pager::new(
            &self.binary,
            Some(self.dir.path().join(format!("{mode}.db"))),
        )
        .with_timeout(Duration::from_secs(5))
    }

    fn records(&self) -> [Record; 2] {
        [1, 2].map(|seq| {
            Record::message(
                Link {
                    store: self.stores.meolli.clone(),
                    id: "outgoing".to_owned(),
                    seq,
                },
                Origin {
                    store: self.stores.meolli.clone(),
                    id: 100 + seq,
                },
                self.stores.pager.clone(),
                "test-agent".to_owned(),
                Some("c123".to_owned()),
                "example (Discord)".to_owned(),
                "private message".to_owned(),
            )
        })
    }
}

#[test]
fn pairs_an_exact_store_and_requires_explicit_rebind() {
    let fixture = Fixture::new();
    let pager = fixture.pager("pair");
    assert_eq!(pager.id().unwrap(), fixture.stores.pager);
    pager.pair(&fixture.stores, PairMode::Ensure).unwrap();
    pager.pair(&fixture.stores, PairMode::Ensure).unwrap();

    let wrong_pager = StorePair {
        pager: OTHER.parse().unwrap(),
        ..fixture.stores.clone()
    };
    assert!(matches!(
        pager.pair(&wrong_pager, PairMode::Ensure),
        Err(RelayError::WrongPager { .. })
    ));
    let rebind = StorePair {
        meolli: OTHER.parse().unwrap(),
        ..fixture.stores.clone()
    };
    assert!(matches!(
        pager.pair(&rebind, PairMode::Ensure),
        Err(RelayError::WrongPeer { .. })
    ));
    pager.pair(&rebind, PairMode::Rebind).unwrap();
    pager.pair(&rebind, PairMode::Ensure).unwrap();
    assert_eq!(
        fs::read_to_string(fixture.dir.path().join("pair.paired")).unwrap(),
        format!("add {MEOLLI}\nrebind {OTHER}\n"),
    );

    fixture
        .pager("pair-race")
        .pair(&fixture.stores, PairMode::Ensure)
        .unwrap();
    assert_eq!(
        fs::read_to_string(fixture.dir.path().join("pair-race.paired")).unwrap(),
        format!("add {MEOLLI}\n"),
    );
}

#[cfg(windows)]
#[test]
fn starts_pager_in_a_console_of_its_own() {
    // A code page belongs to a console, so the change made by this pager shows in a shared one.
    let code_page = |set: &[&str]| {
        let shown = Command::new("chcp.com").args(set).output().unwrap();
        let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
        shown.replace(|c: char| !c.is_ascii_digit(), "")
    };
    let before = code_page(&[]);
    let fixture = Fixture::new();
    fixture.pager("own-console").id().unwrap();
    let after = code_page(&[]);
    code_page(&[&before]);
    assert_eq!(after, before);
}

#[test]
fn validates_outbound_positions_and_retains_only_complete_records() {
    let fixture = Fixture::new();
    let complete = fixture.pager("out-good").out(&fixture.stores, 4).unwrap();
    assert_eq!(complete.end, End::Complete);
    assert_eq!(
        complete
            .lines
            .iter()
            .map(|line| line.link().seq)
            .collect::<Vec<_>>(),
        [17, 18]
    );
    let IncomingRecord::Supported { record, wire } = &complete.lines[0] else {
        panic!("expected a supported record");
    };
    assert_eq!(record.version, Version::V2);
    assert_eq!(record.metadata.event_id.as_deref(), Some("demo"));
    assert_eq!(record.body, "비공개");
    assert!(std::str::from_utf8(wire).unwrap().contains("\\ube44"));
    assert!(!format!("{record:?}").contains("비공개"));

    for (mode, end) in [
        ("out-cut", End::Cut),
        ("out-wrong-store", End::Refused),
        ("out-gap", End::Refused),
        ("out-too-long", End::Refused),
    ] {
        let batch = fixture.pager(mode).out(&fixture.stores, 4).unwrap();
        assert_eq!(batch.end, end, "{mode}");
        assert_eq!(batch.lines.len(), 1, "{mode}");
        assert_eq!(batch.lines[0].origin().id, 17, "{mode}");
    }

    let batch = fixture
        .pager("out-unknown")
        .out(&fixture.stores, 4)
        .unwrap();
    assert_eq!(batch.end, End::Refused);
    let [_, IncomingRecord::Unsupported { header, .. }] = batch.lines.as_slice() else {
        panic!("expected the supported prefix and unsupported header");
    };
    assert_eq!(
        (header.version, header.link.seq, header.origin.id),
        (19, 18, 18)
    );
}

#[test]
fn correlates_import_results_and_preserves_committed_prefixes() {
    let fixture = Fixture::new();
    let records = fixture.records();
    for (mode, end, count) in [
        ("in-good", End::Complete, 2),
        ("in-cut", End::Cut, 1),
        ("in-io", End::Retry, 1),
        ("in-refused", End::Refused, 2),
        ("in-deferred", End::Deferred, 2),
        ("in-divergent", End::Refused, 1),
    ] {
        let batch = fixture
            .pager(mode)
            .import(&fixture.stores, &records)
            .unwrap();
        assert_eq!(batch.end, end, "{mode}");
        assert_eq!(batch.lines.len(), count, "{mode}");
        assert_eq!(batch.lines[0].status, Status::Imported, "{mode}");
        assert_eq!(batch.lines[0].origin_id, 101, "{mode}");
    }

    let broken = fixture
        .pager("in-after-deferred")
        .import(&fixture.stores, &records)
        .unwrap();
    assert_eq!(broken.end, End::Refused);
    assert_eq!(broken.lines.len(), 1);
    assert_eq!(broken.lines[0].status, Status::Deferred);

    let mut gap = fixture.records();
    gap[1].link.seq = 4;
    assert!(matches!(
        fixture.pager("in-good").import(&fixture.stores, &gap),
        Err(RelayError::InvalidRecord),
    ));
    let mut oversized = fixture.records();
    oversized[1].body = "x".repeat(meolli_relay::MAX_BODY_BYTES + 1);
    assert!(matches!(
        fixture.pager("in-good").import(&fixture.stores, &oversized),
        Err(RelayError::InvalidRecord),
    ));
}

#[test]
fn drains_both_outputs_while_writing_and_returns_a_prefix_on_timeout() {
    let fixture = Fixture::new();
    let mut records = fixture.records();
    for record in &mut records {
        record.body = "x".repeat(64 * 1024);
    }
    let batch = fixture
        .pager("in-pipes")
        .import(&fixture.stores, &records)
        .unwrap();
    assert_eq!(batch.end, End::Complete);
    assert_eq!(batch.lines[0].status, Status::Rejected);
    assert_eq!(batch.lines[0].reason.as_ref().unwrap().len(), 128 * 1024);

    let start = Instant::now();
    let batch = fixture
        .pager("in-timeout")
        .with_timeout(Duration::from_millis(750))
        .import(&fixture.stores, &records)
        .unwrap();
    assert_eq!(batch.end, End::TimedOut);
    assert_eq!(batch.lines.len(), 1);
    assert_eq!(batch.lines[0].origin_id, 101);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn acknowledges_with_the_current_link_and_classifies_a_cut_ack() {
    let fixture = Fixture::new();
    let batch = fixture.pager("out-good").out(&fixture.stores, 4).unwrap();
    let ack = RelayResult::answer(&batch.lines[0], Status::Imported, None);
    assert_eq!(ack.link.seq, 17);
    assert_eq!(ack.store, fixture.stores.meolli);
    assert_eq!(
        fixture
            .pager("ack")
            .ack(&fixture.stores, std::slice::from_ref(&ack))
            .unwrap(),
        End::Complete
    );
    assert_eq!(
        fixture
            .pager("ack-cut")
            .ack(&fixture.stores, &[ack])
            .unwrap(),
        End::Cut
    );
}

#[test]
fn keeps_wait_stdin_open_and_closes_it_on_cancellation() {
    let fixture = Fixture::new();
    let cancel = AtomicBool::new(false);
    let duration = Duration::from_secs(1);
    for (mode, want) in [
        ("wait-ready", Wait::Ready),
        ("wait-elapsed", Wait::Elapsed),
        ("wait-fallback", Wait::PollFallback),
        ("wait-empty", Wait::Cancelled),
    ] {
        assert_eq!(fixture.pager(mode).wait(duration, &cancel).unwrap(), want);
    }
    assert!(matches!(
        fixture.pager("wait-malformed").wait(duration, &cancel),
        Err(RelayError::Protocol),
    ));
    let directory = fixture.dir.path();
    thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(4);
            while !directory.join("wait-cancel.started").is_file() {
                assert!(Instant::now() < deadline, "fixture did not start");
                thread::sleep(Duration::from_millis(10));
            }
            cancel.store(true, Ordering::Relaxed);
        });
        assert_eq!(
            fixture
                .pager("wait-cancel")
                .wait(duration, &cancel)
                .unwrap(),
            Wait::Cancelled
        );
    });
    assert!(
        directory.join("wait-cancel.closed").is_file(),
        "fixture did not see EOF"
    );
}
