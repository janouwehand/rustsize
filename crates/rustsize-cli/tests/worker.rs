use crossbeam_channel::bounded;
use rustsize_cli::worker::IndexWorker;
use rustsize_core::{DirEntryData, EntryId};
use rustsize_scan::{EventKind, Phase, ScanEvent};
use rustsize_tui::{BrowserDataSource, ScanState};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

fn id(record: u64) -> EntryId {
    EntryId {
        volume: 1,
        record,
        sequence: 1,
    }
}

fn entry(record: u64, parent: Option<u64>, name: &str, is_dir: bool) -> DirEntryData {
    DirEntryData {
        is_reparse: false,
        is_metadata: false,
        links: 1,
        alloc_unknown: false,
        ads_count: 0,
        namespace: 0,
        id: id(record),
        parent: parent.map(id),
        name: name.into(),
        is_dir,
        logical_size: if is_dir { 0 } else { 10 },
        allocated_size: if is_dir { 0 } else { 16 },
    }
}

#[test]
fn worker_resolves_out_of_order_and_discards_stale_events() {
    let (tx, rx) = bounded(8);
    let mut worker = IndexWorker::start_events(rx, 2, "demo".into(), || {});
    for (generation, kind) in [
        (1, EventKind::Batch(vec![entry(9, None, "stale", false)])),
        (2, EventKind::Batch(vec![entry(2, Some(1), "file", false)])),
        (2, EventKind::Batch(vec![entry(1, None, "root", true)])),
        (1, EventKind::Phase(Phase::Cancelled)),
        (2, EventKind::Phase(Phase::Complete)),
    ] {
        tx.send(ScanEvent { generation, kind }).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(frame) = worker.poll() {
            if frame.stats.state == ScanState::Complete {
                assert_eq!(frame.stats.phase.as_deref(), Some("Complete"));
                assert_eq!(frame.stats.records_done, 2);
                assert_eq!(frame.stats.unresolved, 0);
                assert_eq!(frame.stats.discovered_allocated, 16);
                assert_eq!(frame.snapshot.entries.len(), 1);
                assert_eq!(frame.snapshot.entries[0].name, "file");
                assert_eq!(frame.snapshot.entries[0].logical, 10);
                assert_eq!(frame.snapshot.entries[0].file_count, 1);
                break;
            }
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn root_view_attaches_out_of_order_ntfs_references_and_rejects_stale_sequence() {
    let (tx, rx) = bounded(8);
    let mut worker = IndexWorker::start_events(rx, 1, "C:\\".into(), || {});
    let ntfs_id = |record, sequence| EntryId {
        volume: u64::from(b'C'),
        record,
        sequence,
    };
    let mut file = entry(42, None, "file", false);
    file.id = ntfs_id(42, 4);
    file.parent = Some(ntfs_id(20, 7));
    let mut stale = entry(43, None, "stale", false);
    stale.id = ntfs_id(43, 2);
    stale.parent = Some(ntfs_id(20, 6));
    let mut directory = entry(20, None, "directory", true);
    directory.id = ntfs_id(20, 7);
    directory.parent = Some(ntfs_id(5, 5));
    let mut root = entry(5, None, ".", true);
    root.id = ntfs_id(5, 5);
    for kind in [
        EventKind::Batch(vec![file, stale]),
        EventKind::Batch(vec![directory]),
        EventKind::Batch(vec![root]),
        EventKind::Phase(Phase::Complete),
    ] {
        tx.send(ScanEvent {
            generation: 1,
            kind,
        })
        .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(frame) = worker.poll() {
            if frame.stats.state == ScanState::Complete {
                assert_eq!(frame.stats.unresolved, 1);
                assert_eq!(frame.snapshot.entries.len(), 1);
                assert_eq!(frame.snapshot.entries[0].name, "directory");
                assert_eq!(frame.snapshot.entries[0].allocated, 16);
                break;
            }
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    worker.navigate(
        Some(ntfs_id(20, 7)),
        vec!["C:\\".into(), "directory".into()],
    );
    loop {
        if let Some(frame) = worker.poll() {
            assert_eq!(frame.snapshot.entries.len(), 1);
            assert_eq!(frame.snapshot.entries[0].name, "file");
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn search_returns_wildcard_matches_with_semicolon_separation() {
    let (tx, rx) = bounded(8);
    let mut worker = IndexWorker::start_events(rx, 1, "root".into(), || {});
    for kind in [
        EventKind::Batch(vec![
            entry(1, None, "root", true),
            entry(2, Some(1), "holiday.jpg", false),
            entry(3, Some(1), "piano.png", false),
            entry(4, Some(1), "notes.txt", false),
        ]),
        EventKind::Phase(Phase::Complete),
    ] {
        tx.send(ScanEvent {
            generation: 1,
            kind,
        })
        .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while worker.poll().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }

    worker.request_search("*.jpg;*ano*.p*".into());
    let result = loop {
        if let Some(result) = worker.poll_search() {
            break result;
        }
        assert!(Instant::now() < deadline, "search did not resolve");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(result.error, None);
    assert_eq!(result.total, 2);
    let paths: Vec<&str> = result.entries.iter().map(|hit| hit.path.as_str()).collect();
    assert!(paths.contains(&"holiday.jpg"), "{paths:?}");
    assert!(paths.contains(&"piano.png"), "{paths:?}");
}

#[test]
fn cancellation_stops_worker_even_with_open_stream() {
    let (_tx, rx) = bounded(1);
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stopped);
    let worker = IndexWorker::start_events(rx, 1, "demo".into(), move || {
        flag.store(true, Ordering::Release)
    });
    worker.cancel();
    drop(worker);
    assert!(stopped.load(Ordering::Acquire));
}

#[test]
fn bounded_flood_reaches_complete_even_if_ui_polls_slowly() {
    let (tx, rx) = bounded(1);
    let mut worker = IndexWorker::start_events(rx, 1, "root".into(), || {});
    let producer = thread::spawn(move || {
        tx.send(ScanEvent {
            generation: 1,
            kind: EventKind::Batch(vec![entry(1, None, "root", true)]),
        })
        .unwrap();
        for batch in 0..500 {
            let entries = (0..100)
                .map(|i| entry(2 + batch * 100 + i, Some(1), "file", false))
                .collect();
            tx.send(ScanEvent {
                generation: 1,
                kind: EventKind::Batch(entries),
            })
            .unwrap();
        }
        tx.send(ScanEvent {
            generation: 1,
            kind: EventKind::Phase(Phase::Complete),
        })
        .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        thread::sleep(Duration::from_millis(150));
        if let Some(frame) = worker.poll() {
            if frame.stats.state == ScanState::Complete {
                assert_eq!(frame.stats.records_done, 50_001);
                break;
            }
        }
        assert!(Instant::now() < deadline, "completion stalled");
    }
    producer.join().unwrap();
}
