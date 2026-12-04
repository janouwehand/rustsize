use crate::{send, EventKind, Generation, Phase, ScanEngine, ScanEvent, ScanHandle};
use crossbeam_channel::bounded;
use rustsize_core::{DirEntryData, EntryId};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};

#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

#[cfg(windows)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let file = fs::File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The file owns a valid handle and info points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return None;
    }
    Some((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(not(any(unix, windows)))]
fn identity(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Best-effort, non-recursive filesystem traversal.
pub struct TraversalEngine {
    pub path: PathBuf,
}

impl TraversalEngine {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

#[cfg(windows)]
fn reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn allocated(path: &Path, fallback: u64) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut high = 0;
    // The sentinel is ambiguous; use logical size if the query fails.
    unsafe {
        windows_sys::Win32::Foundation::SetLastError(0);
        let low = GetCompressedFileSizeW(wide.as_ptr(), &mut high);
        if low == u32::MAX && windows_sys::Win32::Foundation::GetLastError() != 0 {
            fallback
        } else {
            (u64::from(high) << 32) | u64::from(low)
        }
    }
}

#[cfg(not(windows))]
fn allocated(_path: &Path, fallback: u64) -> u64 {
    fallback
}

impl ScanEngine for TraversalEngine {
    fn start(&self, generation: Generation) -> ScanHandle {
        let (sender, receiver) = bounded(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let root = self.path.clone();
        let worker = thread::spawn(move || {
            let emit = |kind| send(&sender, ScanEvent { generation, kind }, &flag);
            if !emit(EventKind::Phase(Phase::Discovering))
                || !emit(EventKind::Phase(Phase::Reading))
            {
                return;
            }
            let mut pending = vec![(root, None)];
            let mut batch = Vec::with_capacity(256);
            let mut skipped = 0u64;
            let mut next = 1u64;
            let mut ids = HashMap::new();
            let mut identity_unavailable = 0u64;
            while let Some((path, parent)) = pending.pop() {
                if flag.load(Ordering::Acquire) {
                    break;
                }
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                let is_reparse = reparse(&metadata);
                let is_dir = metadata.is_dir();
                let key = if !is_dir && !is_reparse {
                    identity(&path)
                } else {
                    None
                };
                if !is_dir && !is_reparse && key.is_none() {
                    identity_unavailable += 1;
                }
                let id = if let Some(id) = key.and_then(|key| ids.get(&key).copied()) {
                    id
                } else {
                    let id = EntryId {
                        volume: 1,
                        record: next,
                        sequence: 1,
                    };
                    next += 1;
                    if let Some(key) = key {
                        ids.insert(key, id);
                    }
                    id
                };
                let size = if is_dir || is_reparse {
                    0
                } else {
                    metadata.len()
                };
                batch.push(DirEntryData {
                    id,
                    parent,
                    name: path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    is_dir,
                    logical_size: size,
                    allocated_size: if is_dir || is_reparse {
                        0
                    } else {
                        allocated(&path, size)
                    },
                    is_reparse,
                    is_metadata: false,
                    links: 1,
                    alloc_unknown: false,
                    ads_count: 0,
                    namespace: 0,
                });
                if batch.len() == 256 && !emit(EventKind::Batch(std::mem::take(&mut batch))) {
                    return;
                }
                if is_dir && !is_reparse {
                    match fs::read_dir(&path) {
                        Ok(entries) => {
                            for entry in entries {
                                match entry {
                                    Ok(entry) => pending.push((entry.path(), Some(id))),
                                    Err(_) => skipped += 1,
                                }
                            }
                        }
                        Err(_) => skipped += 1,
                    }
                }
            }
            if flag.load(Ordering::Acquire) {
                let _ = sender.try_send(ScanEvent {
                    generation,
                    kind: EventKind::Phase(Phase::Cancelled),
                });
                return;
            }
            if !batch.is_empty() && !emit(EventKind::Batch(batch)) {
                return;
            }
            let message = if skipped > 0 {
                format!("not everything could be scanned; {skipped} paths skipped")
            } else {
                "Traversal scan completed".into()
            };
            let _ = emit(EventKind::Diagnostics {
                message,
                rejected: skipped,
                unresolved: 0,
                reasons: vec![
                    ("Hardlink identity unavailable".into(), identity_unavailable),
                    ("Allocated size may be unavailable".into(), 1),
                ],
            });
            let _ = emit(EventKind::Phase(if skipped > 0 {
                Phase::PartialError
            } else {
                Phase::Complete
            }));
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
    use rustsize_core::TreeIndex;

    #[test]
    fn traversal_batches_generation_and_totals() {
        let path = std::env::temp_dir().join(format!("rustsize-traversal-{}", std::process::id()));
        fs::create_dir_all(path.join("nested")).unwrap();
        fs::write(path.join("nested").join("file"), b"hello").unwrap();
        let scan = TraversalEngine::new(&path).start(42);
        let mut index = TreeIndex::new();
        let mut root = None;
        let mut complete = false;
        while let Ok(event) = scan.receiver.recv() {
            assert_eq!(event.generation, 42);
            match event.kind {
                EventKind::Batch(entries) => {
                    assert!(entries.len() <= 256);
                    for entry in entries {
                        if entry.parent.is_none() {
                            root = Some(entry.id);
                        }
                        index.insert(entry);
                    }
                }
                EventKind::Phase(Phase::Complete) => {
                    complete = true;
                    break;
                }
                EventKind::Phase(Phase::PartialError) => break,
                _ => {}
            }
        }
        assert!(complete);
        assert_eq!(index.aggregate(root.unwrap()).logical_size, 5);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn cancellation_stops_worker() {
        let scan =
            TraversalEngine::new(std::env::temp_dir().join("rustsize-cancel-no-scan")).start(9);
        scan.cancel();
        scan.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn directory_symlink_is_not_followed_when_creation_is_allowed() {
        let base = std::env::temp_dir().join(format!("rustsize-reparse-{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("hidden"), b"outside").unwrap();
        if std::os::windows::fs::symlink_dir(&outside, root.join("link")).is_ok() {
            let scan = TraversalEngine::new(&root).start(1);
            let mut saw_link = false;
            while let Ok(event) = scan.receiver.recv() {
                match event.kind {
                    EventKind::Batch(entries) => {
                        for entry in entries {
                            assert_ne!(entry.name, "hidden");
                            if entry.name == "link" {
                                saw_link = entry.is_reparse;
                            }
                        }
                    }
                    EventKind::Phase(Phase::Complete | Phase::PartialError) => break,
                    _ => {}
                }
            }
            assert!(saw_link);
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn junction_is_not_followed_when_creation_is_allowed() {
        let base = std::env::temp_dir().join(format!("rustsize-junction-{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("hidden"), b"outside").unwrap();
        let link = root.join("junction");
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|output| output.status.success());
        if created {
            let scan = TraversalEngine::new(&root).start(1);
            let mut saw_junction = false;
            while let Ok(event) = scan.receiver.recv() {
                match event.kind {
                    EventKind::Batch(entries) => {
                        for entry in entries {
                            assert_ne!(entry.name, "hidden");
                            if entry.name == "junction" {
                                saw_junction = entry.is_reparse;
                            }
                        }
                    }
                    EventKind::Phase(Phase::Complete | Phase::PartialError) => break,
                    _ => {}
                }
            }
            assert!(saw_junction);
            fs::remove_dir(&link).unwrap();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn denied_directory_counts_as_skipped_when_acl_is_available() {
        let base = std::env::temp_dir().join(format!("rustsize-denied-{}", std::process::id()));
        let denied = base.join("denied");
        fs::create_dir_all(&denied).unwrap();
        let acl = |args: &[&str]| {
            std::process::Command::new("icacls")
                .arg(&denied)
                .args(args)
                .output()
                .is_ok_and(|output| output.status.success())
        };
        let applied = acl(&["/deny", "*S-1-1-0:(OI)(CI)(RX)"]);
        let mut diagnostics = None;
        let mut partial = false;
        let denied_access = applied && fs::read_dir(&denied).is_err();
        if denied_access {
            let scan = TraversalEngine::new(&base).start(1);
            while let Ok(event) = scan.receiver.recv() {
                match event.kind {
                    EventKind::Diagnostics {
                        rejected, message, ..
                    } => {
                        diagnostics = Some((rejected, message));
                    }
                    EventKind::Phase(Phase::PartialError) => {
                        partial = true;
                        break;
                    }
                    EventKind::Phase(Phase::Complete) => break,
                    _ => {}
                }
            }
        }
        if applied {
            assert!(acl(&["/remove:d", "*S-1-1-0"]), "restore ACL");
        }
        fs::remove_dir_all(base).unwrap();
        if denied_access {
            let (rejected, message) = diagnostics.expect("diagnostics emitted");
            assert_eq!(rejected, 1);
            assert!(message.contains("1 paths skipped"));
            assert!(partial);
        }
    }
}
