use crate::{send, EventKind, Generation, Phase, ScanEngine, ScanEvent, ScanHandle};
use crossbeam_channel::{bounded, Sender};
use rustsize_core::{DirEntryData, EntryId, TreeIndex};
use rustsize_ntfs::{
    bootstrap_mft, decode_record, AttributeValue, BlockSource, Geometry, Reason, ReasonCounters,
    Record,
};
use std::{
    io,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};

const BLOCK: usize = 4 * 1024 * 1024;
const BATCH: usize = 256;
const REF_MASK: u64 = (1u64 << 48) - 1;
/// System metadata records 0..16 (root, record 5, is kept).
fn is_metadata_ref(reference: u64) -> bool {
    let n = reference & REF_MASK;
    n < 16 && n != 5
}

/// Read-only MFT scan of a drive-letter volume.
pub struct MftEngine {
    pub path: PathBuf,
}

impl MftEngine {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

struct CheckedSource<S> {
    source: S,
    cancel: Arc<AtomicBool>,
}
impl<S: BlockSource> BlockSource for CheckedSource<S> {
    fn read_exact_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        self.source.read_exact_at(offset, buffer)?;
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        Ok(())
    }
}

#[cfg(windows)]
struct CancellableVolume {
    volume: rustsize_win::Volume,
    cancel: Arc<AtomicBool>,
}

#[cfg(windows)]
impl BlockSource for CancellableVolume {
    fn read_exact_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.volume
            .read_exact_at_cancellable(offset, buffer, &self.cancel)
            .map_err(|error| match error {
                rustsize_win::VolumeError::Cancelled => {
                    io::Error::new(io::ErrorKind::Interrupted, error)
                }
                _ => io::Error::other(error),
            })
    }
}

fn emit(
    sender: &Sender<ScanEvent>,
    generation: Generation,
    cancel: &AtomicBool,
    kind: EventKind,
) -> bool {
    send(sender, ScanEvent { generation, kind }, cancel)
}

fn scan<S: BlockSource>(
    source: S,
    geometry: Geometry,
    volume: u64,
    generation: Generation,
    sender: &Sender<ScanEvent>,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let mut source = CheckedSource {
        source,
        cancel: Arc::clone(&cancel),
    };
    if !emit(
        sender,
        generation,
        &cancel,
        EventKind::Phase(Phase::Bootstrapping),
    ) {
        return Ok(());
    }
    let stream = bootstrap_mft(&mut source, geometry).map_err(|e| e.to_string())?;
    if !emit(
        sender,
        generation,
        &cancel,
        EventKind::Phase(Phase::Reading),
    ) {
        return Ok(());
    }
    let record_size = geometry.bytes_per_record as usize;
    let block_size = (BLOCK / record_size).max(1) * record_size;
    let mut offset = 0u64;
    let mut rejected = 0u64;
    let mut unresolved = 0u64;
    let mut missing_name = 0u64;
    let mut recovered = 0u64;
    let mut changed_during_scan = 0u64;
    let mut metadata_excluded = 0u64;
    let mut unknown_allocation = 0u64;
    let mut reasons = ReasonCounters::default();
    let mut batch = Vec::with_capacity(BATCH);
    let mut block = Vec::new();
    let mut tree = TreeIndex::new();
    while offset + record_size as u64 <= stream.len() && !cancel.load(Ordering::Acquire) {
        let length =
            ((stream.len() - offset).min(block_size as u64) as usize / record_size) * record_size;
        block.resize(length, 0);
        stream
            .read_exact_at(&mut source, offset, &mut block)
            .map_err(|e| e.to_string())?;
        for (i, bytes) in block.chunks_exact(record_size).enumerate() {
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            let number = offset / record_size as u64 + i as u64;
            // A decode failure on a live volume is often a torn read (the record was
            // being written). Re-read the record once before rejecting it.
            // An all-zero slot is an unused record, not a corrupt one.
            if bytes.iter().all(|&b| b == 0) {
                continue;
            }
            let decoded: Result<Option<Record>, ()> = match decode_record(bytes, &geometry) {
                Ok(v) => Ok(v),
                Err(_) => {
                    let record_offset = offset + (i * record_size) as u64;
                    let mut retry = vec![0u8; record_size];
                    let retry_result = stream
                        .read_exact_at(&mut source, record_offset, &mut retry)
                        .map_err(|e| format!("io {e}"))
                        .and_then(|()| {
                            decode_record(&retry, &geometry).map_err(|e| format!("{e:?}"))
                        });
                    match retry_result {
                        Ok(v) => {
                            recovered += 1;
                            Ok(v)
                        }
                        Err(_) => Err(()),
                    }
                }
            };
            let mut record = match decoded {
                Ok(Some(r)) if r.base_reference == 0 && u64::from(r.number) == number => r,
                Ok(Some(r)) if r.base_reference != 0 => continue,
                Ok(None) => continue,
                _ => {
                    rejected += 1;
                    continue;
                }
            };
            if record.attributes.iter().any(|a| a.kind == 0x20) {
                match stream.read_merged_record(&mut source, number, &mut reasons) {
                    Ok(Some(r)) => record = r,
                    Ok(None) => {
                        // Was in use at the first read, unused or changed at the re-read.
                        unresolved += 1;
                        changed_during_scan += 1;
                        continue;
                    }
                    _ => {
                        unresolved += 1;
                        continue;
                    }
                }
            }
            let names: Vec<_> = record
                .attributes
                .iter()
                .filter_map(|a| match &a.value {
                    AttributeValue::FileName {
                        parent_reference,
                        namespace,
                        name,
                    } => Some((*namespace, *parent_reference, name)),
                    _ => None,
                })
                .collect();
            if names.is_empty() {
                unresolved += 1;
                missing_name += 1;
                continue;
            }
            let links = u32::try_from(names.iter().filter(|(ns, _, _)| *ns != 2).count())
                .unwrap_or(u32::MAX);
            let id = EntryId {
                volume,
                record: number,
                sequence: record.sequence,
            };
            let mut logical = 0u64;
            let mut allocated = 0u64;
            let mut stream_names = std::collections::HashSet::new();
            let mut logical_names = std::collections::HashSet::new();
            let mut alloc_unknown = false;
            for a in record.attributes.iter().filter(|a| a.kind == 0x80) {
                if !a.name.is_empty() {
                    stream_names.insert(a.name.clone());
                }
                if a.flags & !0x8001 != 0 {
                    alloc_unknown = true;
                }
                match &a.value {
                    AttributeValue::Resident { length } => {
                        if logical_names.insert(a.name.clone()) {
                            logical = logical.saturating_add(u64::from(*length));
                        }
                    }
                    AttributeValue::Nonresident {
                        lowest_vcn,
                        logical: len,
                        runs,
                        ..
                    } => {
                        if *lowest_vcn == 0 && logical_names.insert(a.name.clone()) {
                            logical = logical.saturating_add(*len);
                        }
                        for run in runs.iter().filter(|r| r.lcn.is_some()) {
                            allocated = allocated.saturating_add(
                                run.clusters
                                    .saturating_mul(u64::from(geometry.bytes_per_cluster)),
                            );
                        }
                    }
                    _ => {}
                }
            }
            let is_reparse = record.attributes.iter().any(|a| a.kind == 0xc0 || matches!(a.value, AttributeValue::StandardInformation { flags } if flags & 0x400 != 0));
            // Reparse-backed files may be externally backed (WOF/dedup); their
            // physical allocation cannot be established from $DATA alone.
            alloc_unknown |= is_reparse && !record.directory;
            // Metadata records and everything that lives only inside them (for
            // example $Extend's children) are excluded, not unresolved.
            let is_metadata = is_metadata_ref(number);
            let inside_metadata =
                !names.is_empty() && names.iter().all(|(_, p, _)| is_metadata_ref(*p));
            if is_metadata || inside_metadata {
                metadata_excluded = metadata_excluded.saturating_add(1);
                continue;
            }
            if alloc_unknown {
                unknown_allocation = unknown_allocation.saturating_add(1);
            }
            for &(namespace, parent_ref, name) in &names {
                if namespace == 2
                    && names.iter().any(|(ns, parent, other)| {
                        *ns != 2 && *parent == parent_ref && *other == name
                    })
                {
                    continue;
                }
                let parent = if number == 5 {
                    None
                } else {
                    Some(EntryId {
                        volume,
                        record: parent_ref & REF_MASK,
                        sequence: (parent_ref >> 48) as u16,
                    })
                };
                let entry = DirEntryData {
                    id,
                    parent,
                    name: String::from_utf16_lossy(name)
                        .chars()
                        .map(|c| if c.is_control() { '\u{fffd}' } else { c })
                        .collect(),
                    is_dir: record.directory,
                    logical_size: logical,
                    allocated_size: allocated,
                    is_reparse,
                    is_metadata,
                    links,
                    ads_count: u32::try_from(stream_names.len()).unwrap_or(u32::MAX),
                    alloc_unknown,
                    namespace,
                };
                tree.insert(entry.clone());
                batch.push(entry);
                if batch.len() == BATCH
                    && !emit(
                        sender,
                        generation,
                        &cancel,
                        EventKind::Batch(std::mem::replace(&mut batch, Vec::with_capacity(BATCH))),
                    )
                {
                    return Ok(());
                }
            }
        }
        offset += length as u64;
    }
    if !batch.is_empty() && !emit(sender, generation, &cancel, EventKind::Batch(batch)) {
        return Ok(());
    }
    let mismatches = tree.aggregate_mismatches();
    for (id, incremental, computed) in &mismatches {
        let _ = emit(sender, generation, &cancel, EventKind::Diagnostics {
            message: format!("Aggregate mismatch for {id:?}: incremental {incremental:?}, bottom-up {computed:?}"),
            rejected: 0,
            unresolved: 1,
            reasons: vec![("Aggregate mismatch".into(), 1)],
        });
    }
    let reasons_unresolved = [Reason::Incomplete, Reason::Io, Reason::ResourceLimit]
        .into_iter()
        .map(|r| reasons.unresolved(r))
        .sum::<u64>();
    let reasons_rejected = [
        Reason::Malformed,
        Reason::DuplicateAttribute,
        Reason::InvalidReference,
        Reason::Cycle,
    ]
    .into_iter()
    .map(|r| reasons.rejected(r))
    .sum::<u64>();
    let mut breakdown = Vec::new();
    if metadata_excluded > 0 {
        breakdown.push(("Metadata excluded".to_string(), metadata_excluded));
    }
    if unknown_allocation > 0 {
        breakdown.push(("Unknown allocation".to_string(), unknown_allocation));
    }
    if recovered > 0 {
        breakdown.push(("Recovered on re-read (not rejected)".to_string(), recovered));
    }
    if rejected > 0 {
        breakdown.push(("Rejected: malformed record".to_string(), rejected));
    }
    if missing_name > 0 {
        breakdown.push(("Unresolved: missing name".to_string(), missing_name));
    }
    if changed_during_scan > 0 {
        breakdown.push((
            "Unresolved: changed during scan".to_string(),
            changed_during_scan,
        ));
    }
    for (reason, label) in [
        (Reason::Malformed, "Malformed"),
        (Reason::Io, "I/O"),
        (Reason::DuplicateAttribute, "Duplicate attribute"),
        (Reason::InvalidReference, "Invalid reference"),
        (Reason::Cycle, "Cycle"),
        (Reason::Incomplete, "Incomplete"),
        (Reason::ResourceLimit, "Resource limit"),
    ] {
        for (category, count) in [
            ("Rejected", reasons.rejected(reason)),
            ("Unresolved", reasons.unresolved(reason)),
        ] {
            if count > 0 {
                breakdown.push((format!("{category}: {label}"), count));
            }
        }
    }
    let _ = emit(
        sender,
        generation,
        &cancel,
        EventKind::Diagnostics {
            message: format!("Best-effort live scan; rejected {rejected}, unresolved {unresolved}"),
            rejected: rejected + reasons_rejected,
            unresolved: unresolved.max(reasons_unresolved),
            reasons: breakdown,
        },
    );
    let phase =
        if rejected > 0 || unresolved > 0 || unknown_allocation > 0 || !mismatches.is_empty() {
            Phase::PartialError
        } else {
            Phase::Complete
        };
    let _ = emit(sender, generation, &cancel, EventKind::Phase(phase));
    Ok(())
}

impl ScanEngine for MftEngine {
    fn start(&self, generation: Generation) -> ScanHandle {
        let (sender, receiver) = bounded(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let path = self.path.clone();
        let worker = thread::spawn(move || {
            let _ = emit(
                &sender,
                generation,
                &flag,
                EventKind::Phase(Phase::Discovering),
            );
            let result = open_and_scan(path, generation, &sender, Arc::clone(&flag));
            if flag.load(Ordering::Acquire) {
                let _ = sender.try_send(ScanEvent {
                    generation,
                    kind: EventKind::Phase(Phase::Cancelled),
                });
            } else if let Err(message) = result {
                let _ = emit(
                    &sender,
                    generation,
                    &flag,
                    EventKind::Diagnostics {
                        message,
                        rejected: 0,
                        unresolved: 1,
                        reasons: Vec::new(),
                    },
                );
                let _ = emit(
                    &sender,
                    generation,
                    &flag,
                    EventKind::Phase(Phase::PartialError),
                );
            }
        });
        ScanHandle {
            receiver,
            cancel,
            worker: Some(worker),
        }
    }
}

#[cfg(windows)]
fn open_and_scan(
    path: PathBuf,
    generation: Generation,
    sender: &Sender<ScanEvent>,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let text = path.to_str().ok_or("expected a drive-letter path")?;
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return Err("MFT scan requires a drive-letter path".into());
    }
    let letter = char::from(bytes[0].to_ascii_uppercase());
    let volume = rustsize_win::Volume::open_drive(letter).map_err(|e| e.to_string())?;
    let geometry = volume.geometry();
    scan(
        CancellableVolume {
            volume,
            cancel: Arc::clone(&cancel),
        },
        geometry,
        letter as u64,
        generation,
        sender,
        cancel,
    )
}

#[cfg(not(windows))]
fn open_and_scan(
    _path: PathBuf,
    _generation: Generation,
    _sender: &Sender<ScanEvent>,
    _cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    Err("MFT scanning requires Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Vec<u8>);
    impl BlockSource for Memory {
        fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
            let start = usize::try_from(offset).map_err(|_| io::ErrorKind::UnexpectedEof)?;
            let end = start
                .checked_add(out.len())
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            out.copy_from_slice(self.0.get(start..end).ok_or(io::ErrorKind::UnexpectedEof)?);
            Ok(())
        }
    }
    fn fixture() -> (Memory, Geometry) {
        let geometry = Geometry {
            bytes_per_sector: 512,
            bytes_per_cluster: 1024,
            bytes_per_record: 1024,
            total_clusters: 16,
            mft_start_lcn: 4,
            mft_valid_data_length: 2048,
        };
        let mut record = vec![0u8; 1024];
        record[..4].copy_from_slice(b"FILE");
        record[4..6].copy_from_slice(&48u16.to_le_bytes());
        record[6..8].copy_from_slice(&3u16.to_le_bytes());
        record[16..18].copy_from_slice(&1u16.to_le_bytes());
        record[20..22].copy_from_slice(&56u16.to_le_bytes());
        record[22..24].copy_from_slice(&1u16.to_le_bytes());
        record[24..28].copy_from_slice(&132u32.to_le_bytes());
        record[48..50].copy_from_slice(&0xaabbu16.to_le_bytes());
        record[510..512].copy_from_slice(&0xaabbu16.to_le_bytes());
        record[1022..1024].copy_from_slice(&0xaabbu16.to_le_bytes());
        let a = &mut record[56..128];
        a[..4].copy_from_slice(&0x80u32.to_le_bytes());
        a[4..8].copy_from_slice(&72u32.to_le_bytes());
        a[8] = 1;
        a[24..32].copy_from_slice(&1u64.to_le_bytes());
        a[32..34].copy_from_slice(&64u16.to_le_bytes());
        a[40..48].copy_from_slice(&2048u64.to_le_bytes());
        a[48..56].copy_from_slice(&2048u64.to_le_bytes());
        a[64..71].copy_from_slice(&[0x11, 1, 4, 0x11, 1, 4, 0]);
        record[128..132].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut memory = Memory(vec![0; 16 * 1024]);
        memory.0[4096..5120].copy_from_slice(&record);
        let mut deleted = record.clone();
        deleted[22] = 0;
        memory.0[8192..9216].copy_from_slice(&deleted);
        (memory, geometry)
    }

    #[test]
    fn extension_names_merge_into_one_file() {
        let (mut source, mut geometry) = fixture();
        geometry.total_clusters = 32;
        geometry.mft_valid_data_length = 18 * 1024;
        source.0.resize(32 * 1024, 0);
        let mft = &mut source.0[4096..5120];
        mft[80..88].copy_from_slice(&17u64.to_le_bytes());
        mft[96..104].copy_from_slice(&(18u64 * 1024).to_le_bytes());
        mft[104..112].copy_from_slice(&(18u64 * 1024).to_le_bytes());
        mft[120..127].copy_from_slice(&[0x11, 18, 4, 0, 0, 0, 0]);

        let make_record = |number: u32, name: u8| {
            let mut record = vec![0u8; 1024];
            record[..4].copy_from_slice(b"FILE");
            record[4..6].copy_from_slice(&48u16.to_le_bytes());
            record[6..8].copy_from_slice(&3u16.to_le_bytes());
            record[16..18].copy_from_slice(&1u16.to_le_bytes());
            record[20..22].copy_from_slice(&56u16.to_le_bytes());
            record[22..24].copy_from_slice(&1u16.to_le_bytes());
            record[24..28].copy_from_slice(&156u32.to_le_bytes());
            record[44..48].copy_from_slice(&number.to_le_bytes());
            record[48..50].copy_from_slice(&0xaabbu16.to_le_bytes());
            record[510..512].copy_from_slice(&0xaabbu16.to_le_bytes());
            record[1022..1024].copy_from_slice(&0xaabbu16.to_le_bytes());
            let attribute = &mut record[56..152];
            attribute[..4].copy_from_slice(&0x30u32.to_le_bytes());
            attribute[4..8].copy_from_slice(&96u32.to_le_bytes());
            attribute[16..20].copy_from_slice(&68u32.to_le_bytes());
            attribute[20..22].copy_from_slice(&24u16.to_le_bytes());
            attribute[24..32].copy_from_slice(&(5u64 | (1u64 << 48)).to_le_bytes());
            attribute[88] = 1;
            attribute[89] = 1;
            attribute[90..92].copy_from_slice(&u16::from(name).to_le_bytes());
            record[152..156].copy_from_slice(&u32::MAX.to_le_bytes());
            record
        };
        let mut base = make_record(16, b'a');
        let list = &mut base[152..208];
        list[..4].copy_from_slice(&0x20u32.to_le_bytes());
        list[4..8].copy_from_slice(&56u32.to_le_bytes());
        list[14..16].copy_from_slice(&1u16.to_le_bytes());
        list[16..20].copy_from_slice(&32u32.to_le_bytes());
        list[20..22].copy_from_slice(&24u16.to_le_bytes());
        list[24..28].copy_from_slice(&0x30u32.to_le_bytes());
        list[28..30].copy_from_slice(&32u16.to_le_bytes());
        list[40..48].copy_from_slice(&(17u64 | (1u64 << 48)).to_le_bytes());
        base[208..212].copy_from_slice(&u32::MAX.to_le_bytes());
        base[24..28].copy_from_slice(&212u32.to_le_bytes());
        let mut extension = make_record(17, b'b');
        extension[32..40].copy_from_slice(&(16u64 | (1u64 << 48)).to_le_bytes());
        source.0[4096 + 16 * 1024..4096 + 17 * 1024].copy_from_slice(&base);
        source.0[4096 + 17 * 1024..4096 + 18 * 1024].copy_from_slice(&extension);
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            7,
            &sender,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let entries: Vec<_> = receiver
            .try_iter()
            .filter_map(|e| match e.kind {
                EventKind::Batch(entries) => Some(entries),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(entries.iter().all(|e| e.id.record == 16 && e.links == 2));
    }

    #[test]
    fn named_streams_and_sparse_allocation_are_counted() {
        let (mut source, mut geometry) = fixture();
        geometry.total_clusters = 32;
        geometry.mft_valid_data_length = 17 * 1024;
        source.0.resize(32 * 1024, 0);
        let mft = &mut source.0[4096..5120];
        mft[80..88].copy_from_slice(&16u64.to_le_bytes());
        mft[96..104].copy_from_slice(&(17u64 * 1024).to_le_bytes());
        mft[104..112].copy_from_slice(&(17u64 * 1024).to_le_bytes());
        mft[120..127].copy_from_slice(&[0x11, 17, 4, 0, 0, 0, 0]);

        let mut record = vec![0u8; 1024];
        record[..4].copy_from_slice(b"FILE");
        record[4..6].copy_from_slice(&48u16.to_le_bytes());
        record[6..8].copy_from_slice(&3u16.to_le_bytes());
        record[16..18].copy_from_slice(&1u16.to_le_bytes());
        record[20..22].copy_from_slice(&56u16.to_le_bytes());
        record[22..24].copy_from_slice(&1u16.to_le_bytes());
        record[24..28].copy_from_slice(&268u32.to_le_bytes());
        record[44..48].copy_from_slice(&16u32.to_le_bytes());
        record[48..50].copy_from_slice(&0xaabbu16.to_le_bytes());
        record[510..512].copy_from_slice(&0xaabbu16.to_le_bytes());
        record[1022..1024].copy_from_slice(&0xaabbu16.to_le_bytes());
        let name = &mut record[56..152];
        name[..4].copy_from_slice(&0x30u32.to_le_bytes());
        name[4..8].copy_from_slice(&96u32.to_le_bytes());
        name[16..20].copy_from_slice(&68u32.to_le_bytes());
        name[20..22].copy_from_slice(&24u16.to_le_bytes());
        name[24..32].copy_from_slice(&(5u64 | (1u64 << 48)).to_le_bytes());
        name[88] = 1;
        name[89] = 1;
        name[90..92].copy_from_slice(&u16::from(b'x').to_le_bytes());
        let resident = &mut record[152..184];
        resident[..4].copy_from_slice(&0x80u32.to_le_bytes());
        resident[4..8].copy_from_slice(&32u32.to_le_bytes());
        resident[9] = 1;
        resident[10..12].copy_from_slice(&24u16.to_le_bytes());
        resident[14..16].copy_from_slice(&1u16.to_le_bytes());
        resident[16..20].copy_from_slice(&3u32.to_le_bytes());
        resident[20..22].copy_from_slice(&26u16.to_le_bytes());
        resident[24..26].copy_from_slice(&u16::from(b'a').to_le_bytes());
        let nonresident = &mut record[184..264];
        nonresident[..4].copy_from_slice(&0x80u32.to_le_bytes());
        nonresident[4..8].copy_from_slice(&80u32.to_le_bytes());
        nonresident[8] = 1;
        nonresident[9] = 1;
        nonresident[10..12].copy_from_slice(&64u16.to_le_bytes());
        nonresident[12..14].copy_from_slice(&0x8000u16.to_le_bytes());
        nonresident[14..16].copy_from_slice(&2u16.to_le_bytes());
        nonresident[24..32].copy_from_slice(&3u64.to_le_bytes());
        nonresident[32..34].copy_from_slice(&66u16.to_le_bytes());
        nonresident[40..48].copy_from_slice(&2048u64.to_le_bytes());
        nonresident[48..56].copy_from_slice(&4096u64.to_le_bytes());
        nonresident[64..66].copy_from_slice(&u16::from(b'b').to_le_bytes());
        nonresident[66..75].copy_from_slice(&[0x11, 1, 25, 0x01, 2, 0x11, 1, 1, 0]);
        record[264..268].copy_from_slice(&u32::MAX.to_le_bytes());
        source.0[4096 + 16 * 1024..4096 + 17 * 1024].copy_from_slice(&record);
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            7,
            &sender,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let entry = receiver
            .try_iter()
            .find_map(|e| match e.kind {
                EventKind::Batch(entries) => entries.into_iter().find(|e| e.id.record == 16),
                _ => None,
            })
            .expect("fixture file must be emitted");
        assert_eq!(entry.ads_count, 2);
        assert_eq!(entry.logical_size, 4099);
        assert_eq!(entry.allocated_size, 2048);
    }

    #[test]
    fn fixture_reads_fragmented_stream_and_reports_unresolved() {
        let (source, geometry) = fixture();
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            42,
            &sender,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let events: Vec<_> = receiver.try_iter().collect();
        assert!(events.iter().all(|e| e.generation == 42));
        assert!(events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Diagnostics { unresolved: 1, .. })));
        assert!(events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Phase(Phase::PartialError))));
    }

    #[test]
    fn fixture_reports_rejected_record_reason() {
        let (mut source, geometry) = fixture();
        source.0[8192 + 22] = 1;
        source.0[8192 + 510] = 0;
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            42,
            &sender,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert!(receiver.try_iter().any(|event| matches!(
            event.kind,
            EventKind::Diagnostics { reasons, .. }
                if reasons.contains(&("Rejected: malformed record".to_string(), 1))
        )));
    }

    #[test]
    fn batches_are_ordered_by_record_number() {
        let (mut source, mut geometry) = fixture();
        geometry.total_clusters = 32;
        geometry.mft_valid_data_length = 18 * 1024;
        source.0.resize(32 * 1024, 0);
        let mft = &mut source.0[4096..5120];
        mft[80..88].copy_from_slice(&17u64.to_le_bytes());
        mft[96..104].copy_from_slice(&(18u64 * 1024).to_le_bytes());
        mft[104..112].copy_from_slice(&(18u64 * 1024).to_le_bytes());
        mft[120..127].copy_from_slice(&[0x11, 18, 4, 0, 0, 0, 0]);

        for number in [5u32, 16] {
            let mut record = vec![0u8; 1024];
            record[..4].copy_from_slice(b"FILE");
            record[4..6].copy_from_slice(&48u16.to_le_bytes());
            record[6..8].copy_from_slice(&3u16.to_le_bytes());
            record[16..18].copy_from_slice(&1u16.to_le_bytes());
            record[20..22].copy_from_slice(&56u16.to_le_bytes());
            record[22..24].copy_from_slice(&1u16.to_le_bytes());
            record[24..28].copy_from_slice(&348u32.to_le_bytes());
            record[44..48].copy_from_slice(&number.to_le_bytes());
            record[48..50].copy_from_slice(&0xaabbu16.to_le_bytes());
            record[510..512].copy_from_slice(&0xaabbu16.to_le_bytes());
            record[1022..1024].copy_from_slice(&0xaabbu16.to_le_bytes());
            let attribute = &mut record[56..152];
            attribute[..4].copy_from_slice(&0x30u32.to_le_bytes());
            attribute[4..8].copy_from_slice(&96u32.to_le_bytes());
            attribute[16..20].copy_from_slice(&68u32.to_le_bytes());
            attribute[20..22].copy_from_slice(&24u16.to_le_bytes());
            attribute[24..32].copy_from_slice(&(5u64 | (1u64 << 48)).to_le_bytes());
            attribute[88] = 1;
            attribute[89] = 1;
            attribute[90..92].copy_from_slice(&u16::from(b'x').to_le_bytes());
            let first = record[56..152].to_vec();
            record[152..248].copy_from_slice(&first);
            record[152 + 14..152 + 16].copy_from_slice(&1u16.to_le_bytes());
            record[152 + 24..152 + 32].copy_from_slice(&(6u64 | (2u64 << 48)).to_le_bytes());
            record[152 + 90..152 + 92].copy_from_slice(&u16::from(b'y').to_le_bytes());
            record[248..344].copy_from_slice(&first);
            record[248 + 14..248 + 16].copy_from_slice(&2u16.to_le_bytes());
            record[248 + 89] = 2;
            record[344..348].copy_from_slice(&u32::MAX.to_le_bytes());
            let start = 4096 + number as usize * 1024;
            source.0[start..start + 1024].copy_from_slice(&record);
        }
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            7,
            &sender,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let entries: Vec<DirEntryData> = receiver
            .try_iter()
            .filter_map(|e| match e.kind {
                EventKind::Batch(b) => Some(b),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(
            entries.iter().map(|d| d.id.record).collect::<Vec<_>>(),
            vec![5, 5, 16, 16]
        );
        assert!(entries[..2].iter().all(|d| d.parent.is_none()));
        assert_eq!(entries[2].parent.unwrap().record, 5);
        assert_eq!(entries[3].parent.unwrap().record, 6);
        assert_eq!(entries[3].parent.unwrap().sequence, 2);
        assert!(entries.iter().all(|d| d.links == 2 && d.namespace == 1));
    }

    #[test]
    fn cancelled_source_never_reads() {
        let (source, geometry) = fixture();
        let (sender, receiver) = bounded(16);
        scan(
            source,
            geometry,
            3,
            1,
            &sender,
            Arc::new(AtomicBool::new(true)),
        )
        .unwrap();
        assert!(receiver.is_empty());
    }

    #[test]
    fn cancellation_during_stream_read_stops_scan() {
        struct CancelOnStream {
            memory: Memory,
            flag: Arc<AtomicBool>,
            reads: usize,
        }
        impl BlockSource for CancelOnStream {
            fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
                self.reads += 1;
                let result = self.memory.read_exact_at(offset, out);
                if self.reads == 2 {
                    self.flag.store(true, Ordering::Release);
                }
                result
            }
        }
        let (memory, geometry) = fixture();
        let flag = Arc::new(AtomicBool::new(false));
        let source = CancelOnStream {
            memory,
            flag: Arc::clone(&flag),
            reads: 0,
        };
        let (sender, receiver) = bounded(16);
        assert!(scan(source, geometry, 3, 1, &sender, flag).is_err());
        assert!(!receiver.try_iter().any(|e| matches!(
            e.kind,
            EventKind::Batch(_) | EventKind::Phase(Phase::Complete)
        )));
    }
}
