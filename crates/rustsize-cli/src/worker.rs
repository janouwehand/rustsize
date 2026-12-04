//! Bounded bridge between a scan stream and the browser.
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rustsize_core::{parse_patterns, EntryId, TreeIndex, ViewportSnapshot};
use rustsize_scan::{EventKind, Generation, Phase, ScanEvent, ScanHandle, VIEW_CADENCE};
use rustsize_tui::{
    BrowserDataSource, ScanState, ScanStats, SearchEntry, SearchResult, SnapshotFrame, ViewEntry,
    ViewSnapshot,
};

const LARGEST_LIMIT: usize = 200;
const SEARCH_LIMIT: usize = 1000;

fn largest_entries(index: &TreeIndex, root: Option<EntryId>, allocated: bool) -> Vec<ViewEntry> {
    index
        .largest_files(root, LARGEST_LIMIT, allocated)
        .into_iter()
        .map(|file| {
            ViewEntry::new(
                rustsize_tui::EntryId::with_name_index(
                    file.id.volume,
                    file.id.record,
                    file.id.sequence,
                    file.name_index,
                ),
                file.path,
                false,
                file.logical_size,
                file.allocated_size,
                1,
            )
        })
        .collect()
}

/// Resolve one query against the live index. Wildcards and `;` separation are
/// parsed by the core so the CLI and the TUI agree on pattern semantics.
fn search_entries(index: &TreeIndex, root: EntryId, query: &str) -> SearchResult {
    let patterns = match parse_patterns(query) {
        Ok(patterns) => patterns,
        Err(error) => {
            return SearchResult {
                query: query.to_string(),
                error: Some(error),
                ..SearchResult::default()
            };
        }
    };
    let (hits, total) = index.search(Some(root), &patterns, SEARCH_LIMIT);
    SearchResult {
        query: query.to_string(),
        entries: hits
            .into_iter()
            .map(|hit| SearchEntry {
                id: rustsize_tui::EntryId::with_name_index(
                    hit.id.volume,
                    hit.id.record,
                    hit.id.sequence,
                    hit.name_index,
                ),
                name: hit.name,
                path: hit.path,
                is_dir: hit.is_dir,
                logical: hit.logical_size,
                allocated: hit.allocated_size,
                file_count: hit.files,
            })
            .collect(),
        total,
        truncated: total > SEARCH_LIMIT,
        error: None,
    }
}

pub fn to_core_id(id: rustsize_tui::EntryId) -> EntryId {
    EntryId {
        volume: id.volume,
        record: id.record,
        sequence: id.sequence,
    }
}

pub fn frame(
    view: ViewportSnapshot,
    breadcrumb: Vec<String>,
    mut stats: ScanStats,
) -> SnapshotFrame {
    if view.unresolved > 0 {
        stats.reasons.push((
            "Unresolved: parent not indexed or cyclic".to_string(),
            view.unresolved as u64,
        ));
    }
    stats.unresolved = stats.unresolved.saturating_add(view.unresolved as u64);
    let entries = view
        .rows
        .into_iter()
        .map(|row| {
            let mut view = ViewEntry::new(
                rustsize_tui::EntryId::with_name_index(
                    row.entry.id.volume,
                    row.entry.id.record,
                    row.entry.id.sequence,
                    row.name_index,
                ),
                row.entry.name,
                row.entry.is_dir,
                row.aggregate.logical_size,
                row.aggregate.allocated_size,
                row.aggregate.files,
            );
            view.link_status = if row.is_alias {
                2
            } else if row.is_link {
                1
            } else {
                0
            };
            if row.is_alias || row.is_link {
                view.details_logical = row.entry.logical_size;
                view.details_allocated = row.entry.allocated_size;
            }
            view
        })
        .collect();
    SnapshotFrame {
        snapshot: ViewSnapshot::with_entries(breadcrumb, entries),
        stats,
        scope_note: String::new(),
        largest_logical: Vec::new(),
        largest_allocated: Vec::new(),
    }
}

#[derive(Default)]
struct Shared {
    parent: Option<EntryId>,
    breadcrumb: Vec<String>,
    revision: u64,
    frame: Option<SnapshotFrame>,
    search_seq: u64,
    search_request: Option<(u64, String)>,
    search_result: Option<SearchResult>,
}

struct ScanTiming {
    start: Instant,
    finished: bool,
    samples: VecDeque<(Instant, u64)>,
}

impl ScanTiming {
    fn update(&mut self, stats: &mut ScanStats, now: Instant) {
        if self.finished {
            return;
        }
        stats.elapsed = now.duration_since(self.start);
        while self
            .samples
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) >= Duration::from_secs(2))
        {
            self.samples.pop_front();
        }
        let recent: u64 = self.samples.iter().map(|(_, count)| count).sum();
        stats.rate_per_second =
            (recent as f64 / stats.elapsed.as_secs_f64().clamp(0.001, 2.0)) as u64;
    }

    fn phase(&mut self, phase: Phase, stats: &mut ScanStats, now: Instant) {
        if matches!(
            phase,
            Phase::Complete | Phase::PartialError | Phase::Cancelled
        ) {
            self.update(stats, now);
            self.finished = true;
        }
    }
}

pub struct IndexWorker {
    shared: Arc<Mutex<Shared>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl IndexWorker {
    pub fn start(scan: ScanHandle, generation: Generation, root: String) -> Self {
        Self::start_scoped(scan, generation, root, Vec::new(), String::new())
    }

    pub fn start_scoped(
        scan: ScanHandle,
        generation: Generation,
        root: String,
        scope: Vec<String>,
        scope_note: String,
    ) -> Self {
        let receiver = scan.receiver.clone();
        Self::start_events_scoped(receiver, generation, root, scope, scope_note, move || {
            let _ = scan.join();
        })
    }

    pub fn start_events(
        receiver: crossbeam_channel::Receiver<ScanEvent>,
        generation: Generation,
        root: String,
        shutdown: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self::start_events_scoped(
            receiver,
            generation,
            root,
            Vec::new(),
            String::new(),
            shutdown,
        )
    }

    fn start_events_scoped(
        receiver: crossbeam_channel::Receiver<ScanEvent>,
        generation: Generation,
        root: String,
        scope: Vec<String>,
        scope_note: String,
        shutdown: impl FnOnce() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            breadcrumb: vec![root],
            ..Shared::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&shared);
        let stop = Arc::clone(&cancel);
        let worker = thread::spawn(move || {
            let mut index = TreeIndex::new();
            let mut root_id = None;
            let mut scope_id = None;
            let mut terminal = false;
            let mut stats = ScanStats::default();
            let mut timing = ScanTiming {
                start: Instant::now(),
                finished: false,
                samples: VecDeque::new(),
            };
            let mut last = Instant::now() - VIEW_CADENCE;
            let mut last_largest = Instant::now() - Duration::from_secs(1);
            let mut largest_logical = Vec::new();
            let mut largest_allocated = Vec::new();
            let mut largest_root = None;
            let mut largest_terminal = false;
            let mut searched_seq = 0u64;
            let mut searched_root = None;
            let mut searched_records = 0u64;
            let mut last_search = Instant::now() - Duration::from_secs(1);
            let mut disconnected = false;
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if !disconnected {
                    let first = receiver.recv_timeout(Duration::from_millis(20));
                    if matches!(
                        first,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected)
                    ) {
                        disconnected = true;
                    }
                    for event in first.ok().into_iter().chain(receiver.try_iter()) {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if event.generation != generation {
                            continue;
                        }
                        match event.kind {
                            EventKind::Phase(phase) => {
                                terminal = matches!(
                                    phase,
                                    Phase::Complete | Phase::PartialError | Phase::Cancelled
                                );
                                timing.phase(phase, &mut stats, Instant::now());
                                stats.phase = Some(format!("{phase:?}"));
                                stats.state = match phase {
                                    Phase::Discovering | Phase::Bootstrapping | Phase::Reading => {
                                        ScanState::Scanning
                                    }
                                    Phase::Complete => ScanState::Complete,
                                    Phase::Cancelled => ScanState::Error,
                                    Phase::PartialError if stats.skipped > 0 => ScanState::Partial,
                                    Phase::PartialError => ScanState::Error,
                                };
                                if phase == Phase::Cancelled {
                                    stats.error = Some("Scan cancelled".into());
                                }
                            }
                            EventKind::Batch(entries) => {
                                let before = stats.records_done;
                                for entry in entries {
                                    if entry.parent.is_none() && root_id.is_none() {
                                        root_id = Some(entry.id);
                                    }
                                    if index.get(entry.id).is_none() {
                                        stats.records_done += 1;
                                        stats.discovered_logical = stats
                                            .discovered_logical
                                            .saturating_add(entry.logical_size);
                                        stats.discovered_allocated = stats
                                            .discovered_allocated
                                            .saturating_add(entry.allocated_size);
                                    }
                                    index.insert(entry);
                                }
                                let added = stats.records_done - before;
                                if added > 0 {
                                    timing.samples.push_back((Instant::now(), added));
                                }
                            }
                            EventKind::Diagnostics {
                                message,
                                rejected,
                                unresolved,
                                reasons,
                            } => {
                                stats.skipped = rejected;
                                stats.unresolved = unresolved;
                                stats.reasons = reasons;
                                if rejected > 0 || unresolved > 0 {
                                    stats.error = Some(message);
                                }
                            }
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(20));
                }
                if last.elapsed() >= VIEW_CADENCE {
                    if terminal && scope_id.is_none() && !scope.is_empty() {
                        let mut current = root_id;
                        for component in &scope {
                            current =
                                current.and_then(|id| index.child_dir_by_name(Some(id), component));
                        }
                        scope_id = current;
                        if scope_id.is_none() {
                            stats.state = ScanState::Error;
                            stats.error = Some(
                                "MFT scope could not be resolved; scan the volume root instead"
                                    .into(),
                            );
                        }
                    }
                    let (parent, breadcrumb, current_revision) = {
                        let shared = state.lock().unwrap();
                        (shared.parent, shared.breadcrumb.clone(), shared.revision)
                    };
                    timing.update(&mut stats, Instant::now());
                    let effective_root = if scope.is_empty() { root_id } else { scope_id };
                    let request = { state.lock().unwrap().search_request.clone() };
                    if let Some((seq, query)) = request {
                        let stale_root = effective_root != searched_root;
                        let grew = stats.records_done != searched_records;
                        let due = seq != searched_seq || stale_root || grew;
                        if due && last_search.elapsed() >= Duration::from_millis(250) {
                            if let Some(root) = effective_root {
                                let result = search_entries(&index, root, &query);
                                let mut shared = state.lock().unwrap();
                                if shared.search_seq == seq {
                                    shared.search_result = Some(result);
                                }
                                drop(shared);
                                searched_seq = seq;
                                searched_root = effective_root;
                                searched_records = stats.records_done;
                                last_search = Instant::now();
                            }
                        }
                    }
                    if last_largest.elapsed() >= Duration::from_secs(1)
                        || effective_root != largest_root
                        || (terminal && !largest_terminal)
                    {
                        if let Some(root) = effective_root {
                            largest_logical = largest_entries(&index, Some(root), false);
                            largest_allocated = largest_entries(&index, Some(root), true);
                        } else {
                            largest_logical.clear();
                            largest_allocated.clear();
                        }
                        largest_root = effective_root;
                        largest_terminal = terminal;
                        last_largest = Instant::now();
                    }
                    if let Some(id) = effective_root {
                        let total = index.aggregate(id);
                        stats.discovered_logical = total.logical_size;
                        stats.discovered_allocated = total.allocated_size;
                    }
                    let visible_parent = parent
                        .or(effective_root)
                        .or_else(|| (!scope.is_empty()).then_some(EntryId::default()));
                    let mut next_frame = frame(
                        index.snapshot(visible_parent, 0, usize::MAX),
                        breadcrumb,
                        stats.clone(),
                    );
                    if let Some(id) = effective_root {
                        let total = index.aggregate(id);
                        next_frame.snapshot.total_logical = total.logical_size;
                        next_frame.snapshot.total_allocated = total.allocated_size;
                    }
                    next_frame.scope_note.clone_from(&scope_note);
                    next_frame.largest_logical.clone_from(&largest_logical);
                    next_frame.largest_allocated.clone_from(&largest_allocated);
                    let mut shared = state.lock().unwrap();
                    if shared.revision == current_revision {
                        shared.frame = Some(next_frame);
                    }
                    last = Instant::now();
                }
            }
            shutdown();
        });
        Self {
            shared,
            cancel,
            worker: Some(worker),
        }
    }

    pub fn navigate(&self, parent: Option<EntryId>, breadcrumb: Vec<String>) {
        let mut shared = self.shared.lock().unwrap();
        shared.parent = parent;
        shared.breadcrumb = breadcrumb;
        shared.revision = shared.revision.wrapping_add(1);
        shared.frame = None;
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Queue a query for the worker; any previous answer becomes stale.
    pub fn request_search(&self, query: String) {
        let mut shared = self.shared.lock().unwrap();
        shared.search_seq = shared.search_seq.wrapping_add(1);
        shared.search_request = Some((shared.search_seq, query));
        shared.search_result = None;
    }
}

impl BrowserDataSource for IndexWorker {
    fn poll(&mut self) -> Option<SnapshotFrame> {
        self.shared.lock().unwrap().frame.take()
    }

    fn request_search(&mut self, query: String) {
        IndexWorker::request_search(self, query);
    }

    fn poll_search(&mut self) -> Option<SearchResult> {
        self.shared.lock().unwrap().search_result.take()
    }
}

impl Drop for IndexWorker {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_parent_publishes_only_children() {
        let id = |record| EntryId {
            volume: 1,
            record,
            sequence: 1,
        };
        let entry = |record, parent: Option<u64>, name: &str, is_dir| rustsize_core::DirEntryData {
            id: id(record),
            parent: parent.map(id),
            name: name.into(),
            is_dir,
            ..Default::default()
        };
        let (sender, receiver) = crossbeam_channel::bounded(4);
        let mut worker = IndexWorker::start_events_scoped(
            receiver,
            1,
            "scope".into(),
            vec!["dev".into()],
            String::new(),
            || {},
        );
        sender
            .send(ScanEvent {
                generation: 1,
                kind: EventKind::Batch(vec![
                    entry(1, None, "root", true),
                    entry(2, Some(1), "dev", true),
                    entry(3, Some(2), "inside", false),
                    entry(4, Some(1), "outside", false),
                ]),
            })
            .unwrap();
        sender
            .send(ScanEvent {
                generation: 1,
                kind: EventKind::Phase(Phase::Complete),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(frame) = worker.poll() {
                if frame.stats.state == ScanState::Complete {
                    assert_eq!(frame.snapshot.entries.len(), 1);
                    assert_eq!(frame.snapshot.entries[0].name, "inside");
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn fixture_diagnostics_reach_published_frame() {
        let (sender, receiver) = crossbeam_channel::bounded(4);
        let mut worker = IndexWorker::start_events(receiver, 42, "fixture".into(), || {});
        sender
            .send(ScanEvent {
                generation: 42,
                kind: EventKind::Diagnostics {
                    message: "fixture rejected a malformed record".into(),
                    rejected: 1,
                    unresolved: 0,
                    reasons: vec![("Rejected: malformed record".into(), 1)],
                },
            })
            .unwrap();
        sender
            .send(ScanEvent {
                generation: 42,
                kind: EventKind::Phase(Phase::PartialError),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(frame) = worker.poll() {
                if frame.stats.skipped == 1 {
                    assert_eq!(
                        frame.stats.reasons,
                        vec![("Rejected: malformed record".to_string(), 1)]
                    );
                    break;
                }
            }
            assert!(Instant::now() < deadline, "fixture frame was not published");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn terminal_timing_stays_fixed_in_subsequent_frames() {
        let start = Instant::now();
        for phase in [Phase::Complete, Phase::PartialError, Phase::Cancelled] {
            let mut timing = ScanTiming {
                start,
                finished: false,
                samples: VecDeque::from([(start + Duration::from_secs(1), 100)]),
            };
            let mut stats = ScanStats::default();
            timing.update(&mut stats, start + Duration::from_secs(1));
            assert_eq!(stats.elapsed, Duration::from_secs(1));
            timing.phase(phase, &mut stats, start + Duration::from_millis(1500));
            let terminal = frame(TreeIndex::new().snapshot(None, 0, 0), vec![], stats.clone());
            timing.update(&mut stats, start + Duration::from_secs(10));
            let later = frame(TreeIndex::new().snapshot(None, 0, 0), vec![], stats);
            assert_eq!(terminal.stats.elapsed, Duration::from_millis(1500));
            assert_eq!(later.stats.elapsed, terminal.stats.elapsed);
            assert_eq!(later.stats.rate_per_second, terminal.stats.rate_per_second);
        }
    }
}
