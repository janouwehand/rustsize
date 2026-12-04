//! Scan engines: a raw MFT engine for NTFS volumes, a filesystem traversal
//! fallback, and a simulated engine used by tests.
use crossbeam_channel::{bounded, Receiver, SendTimeoutError, Sender};
use rustsize_core::{DirEntryData, EntryId, TreeIndex};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[cfg_attr(not(windows), allow(dead_code))]
mod mft;
pub use mft::MftEngine;
mod traversal;
pub use traversal::TraversalEngine;
pub const VIEW_CADENCE: Duration = Duration::from_millis(100);
pub type Generation = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Discovering,
    Bootstrapping,
    Reading,
    Complete,
    Cancelled,
    PartialError,
}

#[derive(Clone, Debug)]
pub enum EventKind {
    Phase(Phase),
    Batch(Vec<DirEntryData>),
    Diagnostics {
        message: String,
        rejected: u64,
        unresolved: u64,
        reasons: Vec<(String, u64)>,
    },
}

#[derive(Clone, Debug)]
pub struct ScanEvent {
    pub generation: Generation,
    pub kind: EventKind,
}

/// Consumers must reset this gate when a new generation starts.
pub struct EventGate {
    generation: Generation,
}
impl EventGate {
    pub fn new(generation: Generation) -> Self {
        Self { generation }
    }
    pub fn reset(&mut self, generation: Generation) {
        self.generation = generation;
    }
    pub fn apply(&self, index: &mut TreeIndex, event: ScanEvent) -> Option<Phase> {
        if event.generation != self.generation {
            return None;
        }
        match event.kind {
            EventKind::Batch(entries) => {
                for entry in entries {
                    index.insert(entry);
                }
                None
            }
            EventKind::Phase(phase) => Some(phase),
            EventKind::Diagnostics { .. } => None,
        }
    }
}

pub struct ScanHandle {
    pub receiver: Receiver<ScanEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl ScanHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn join(mut self) -> thread::Result<()> {
        self.cancel();
        self.worker.take().expect("worker exists").join()
    }
}
impl Drop for ScanHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub trait ScanEngine {
    fn start(&self, generation: Generation) -> ScanHandle;
}

/// Finite synthetic data set for tests; each batch and the channel are bounded.
pub struct SimulatedEngine {
    pub directories: u64,
    pub files_per_directory: u64,
    pub batch_size: usize,
    pub channel_capacity: usize,
}
impl Default for SimulatedEngine {
    fn default() -> Self {
        Self {
            directories: 20,
            files_per_directory: 50,
            batch_size: 64,
            channel_capacity: 4,
        }
    }
}

fn send(sender: &Sender<ScanEvent>, mut event: ScanEvent, cancel: &AtomicBool) -> bool {
    loop {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        match sender.send_timeout(event, Duration::from_millis(20)) {
            Ok(()) => return true,
            Err(SendTimeoutError::Disconnected(_)) => return false,
            Err(SendTimeoutError::Timeout(e)) => event = e,
        }
    }
}

impl ScanEngine for SimulatedEngine {
    fn start(&self, generation: Generation) -> ScanHandle {
        let (sender, receiver) = bounded(self.channel_capacity.max(1));
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (directories, files, batch_size) = (
            self.directories,
            self.files_per_directory,
            self.batch_size.max(1),
        );
        let worker = thread::spawn(move || {
            let phase = |p| ScanEvent {
                generation,
                kind: EventKind::Phase(p),
            };
            let run = || -> bool {
                if !send(&sender, phase(Phase::Discovering), &flag)
                    || !send(&sender, phase(Phase::Reading), &flag)
                {
                    return false;
                }
                let id = |record| EntryId {
                    volume: 1,
                    record,
                    sequence: 1,
                };
                let mut batch = Vec::with_capacity(batch_size);
                let mut push = |entry| {
                    batch.push(entry);
                    if batch.len() >= batch_size {
                        let entries = std::mem::replace(&mut batch, Vec::with_capacity(batch_size));
                        send(
                            &sender,
                            ScanEvent {
                                generation,
                                kind: EventKind::Batch(entries),
                            },
                            &flag,
                        )
                    } else {
                        !flag.load(Ordering::Acquire)
                    }
                };
                if !push(DirEntryData {
                    is_reparse: false,
                    is_metadata: false,
                    links: 1,
                    alloc_unknown: false,
                    ads_count: 0,
                    namespace: 0,
                    id: id(1),
                    parent: None,
                    name: "Synthetic scan".into(),
                    is_dir: true,
                    logical_size: 0,
                    allocated_size: 0,
                }) {
                    return false;
                }
                let mut record = 2u64;
                for d in 0..directories {
                    let dir = id(record);
                    record += 1;
                    if !push(DirEntryData {
                        is_reparse: false,
                        is_metadata: false,
                        links: 1,
                        alloc_unknown: false,
                        ads_count: 0,
                        namespace: 0,
                        id: dir,
                        parent: Some(id(1)),
                        name: format!("directory-{d}"),
                        is_dir: true,
                        logical_size: 0,
                        allocated_size: 0,
                    }) {
                        return false;
                    }
                    for f in 0..files {
                        if !push(DirEntryData {
                            is_reparse: false,
                            is_metadata: false,
                            links: 1,
                            alloc_unknown: false,
                            ads_count: 0,
                            namespace: 0,
                            id: id(record),
                            parent: Some(dir),
                            name: format!("file-{f}"),
                            is_dir: false,
                            logical_size: 1000 + f,
                            allocated_size: 4096,
                        }) {
                            return false;
                        }
                        record += 1;
                    }
                }
                if !batch.is_empty()
                    && !send(
                        &sender,
                        ScanEvent {
                            generation,
                            kind: EventKind::Batch(batch),
                        },
                        &flag,
                    )
                {
                    return false;
                }
                send(&sender, phase(Phase::Complete), &flag)
            };
            if !run() && flag.load(Ordering::Acquire) {
                // A full channel must never prevent cancellation or worker shutdown.
                let _ = sender.try_send(phase(Phase::Cancelled));
            }
        });
        ScanHandle {
            receiver,
            cancel,
            worker: Some(worker),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_generation_rejects_stale_events() {
        let engine = SimulatedEngine {
            directories: 100,
            files_per_directory: 100,
            batch_size: 1,
            channel_capacity: 1,
        };
        let scan = engine.start(1);
        scan.cancel();
        scan.join().unwrap();
        let mut gate = EventGate::new(1);
        gate.reset(2);
        let mut index = TreeIndex::new();
        let entry = DirEntryData {
            is_reparse: false,
            is_metadata: false,
            links: 1,
            alloc_unknown: false,
            ads_count: 0,
            namespace: 0,
            id: EntryId {
                volume: 1,
                record: 1,
                sequence: 1,
            },
            parent: None,
            name: "stale".into(),
            is_dir: false,
            logical_size: 1,
            allocated_size: 1,
        };
        assert_eq!(
            gate.apply(
                &mut index,
                ScanEvent {
                    generation: 1,
                    kind: EventKind::Batch(vec![entry])
                }
            ),
            None
        );
        assert!(index.snapshot(None, 0, 10).rows.is_empty());
        assert_eq!(
            gate.apply(
                &mut index,
                ScanEvent {
                    generation: 1,
                    kind: EventKind::Phase(Phase::Complete)
                }
            ),
            None
        );
    }
}
