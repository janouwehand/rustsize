#![forbid(unsafe_code)]
//! Bounds-checked, platform-independent building blocks for NTFS metadata.

use std::{fmt, io};

mod merge;
pub use merge::{Reason, ReasonCounters};

/// Random-access source of volume bytes. Implementations must fill the buffer or return an error.
pub trait BlockSource {
    fn read_exact_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Truncated,
    InvalidGeometry,
    InvalidRunlist,
    InvalidRunlistHeader,
    InvalidRunlistLength,
    InvalidRunlistLcn,
    InvalidRunlistRange,
    InvalidRunlistEmpty,
    InvalidRunlistVcn,
    Overflow,
    InvalidSignature,
    InvalidFixup,
    InvalidRecord,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Geometry {
    pub bytes_per_sector: u32,
    pub bytes_per_cluster: u32,
    pub bytes_per_record: u32,
    pub total_clusters: u64,
    pub mft_start_lcn: u64,
    pub mft_valid_data_length: u64,
}
impl Geometry {
    pub fn validate(&self) -> Result<(), Error> {
        let s = self.bytes_per_sector;
        let c = self.bytes_per_cluster;
        let r = self.bytes_per_record;
        if !s.is_power_of_two()
            || s < 256
            || !c.is_power_of_two()
            || c < s
            || !c.is_multiple_of(s)
            || !r.is_power_of_two()
            || r < s
            || !r.is_multiple_of(s)
            || self.total_clusters == 0
            || self.mft_start_lcn >= self.total_clusters
            || self.mft_valid_data_length < u64::from(r)
        {
            return Err(Error::InvalidGeometry);
        }
        let volume = self
            .total_clusters
            .checked_mul(u64::from(c))
            .ok_or(Error::Overflow)?;
        let mft = self
            .mft_start_lcn
            .checked_mul(u64::from(c))
            .ok_or(Error::Overflow)?;
        if mft.checked_add(u64::from(r)).ok_or(Error::Overflow)? > volume
            || self.mft_valid_data_length > volume
        {
            return Err(Error::InvalidGeometry);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Run {
    pub vcn: u64,
    pub clusters: u64,
    pub lcn: Option<u64>,
}

/// Decode a single mapping-pairs array. LCN deltas are relative to the preceding
/// non-sparse run within this array. A zero header terminates the array.
pub fn decode_runlist(
    bytes: &[u8],
    start_vcn: u64,
    total_clusters: u64,
) -> Result<Vec<Run>, Error> {
    let mut pos = 0usize;
    let mut vcn = start_vcn;
    let mut previous = 0i64;
    let mut runs = Vec::new();
    loop {
        let header = *bytes.get(pos).ok_or(Error::Truncated)?;
        pos += 1;
        if header == 0 {
            return Ok(runs);
        }
        let n = usize::from(header & 15);
        let d = usize::from(header >> 4);
        if n == 0 || n > 8 || d > 8 {
            return Err(Error::InvalidRunlistHeader);
        }
        let end = pos.checked_add(n + d).ok_or(Error::Overflow)?;
        let data = bytes.get(pos..end).ok_or(Error::Truncated)?;
        let mut length_bytes = [0u8; 8];
        length_bytes[..n].copy_from_slice(&data[..n]);
        let clusters = u64::from_le_bytes(length_bytes);
        if clusters == 0 {
            return Err(Error::InvalidRunlistLength);
        }
        let lcn = if d == 0 {
            None
        } else {
            let mut delta_bytes = [if data[n + d - 1] & 0x80 != 0 { 0xff } else { 0 }; 8];
            delta_bytes[..d].copy_from_slice(&data[n..]);
            previous = previous
                .checked_add(i64::from_le_bytes(delta_bytes))
                .ok_or(Error::Overflow)?;
            let lcn = u64::try_from(previous).map_err(|_| Error::InvalidRunlistLcn)?;
            if lcn.checked_add(clusters).ok_or(Error::Overflow)? > total_clusters {
                return Err(Error::InvalidRunlistRange);
            }
            Some(lcn)
        };
        runs.push(Run { vcn, clusters, lcn });
        vcn = vcn.checked_add(clusters).ok_or(Error::Overflow)?;
        pos = end;
    }
}

fn u16_at(b: &[u8], p: usize) -> Result<u16, Error> {
    let s = b
        .get(p..p.checked_add(2).ok_or(Error::Overflow)?)
        .ok_or(Error::Truncated)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], p: usize) -> Result<u32, Error> {
    let s = b
        .get(p..p.checked_add(4).ok_or(Error::Overflow)?)
        .ok_or(Error::Truncated)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(b: &[u8], p: usize) -> Result<u64, Error> {
    let s = b
        .get(p..p.checked_add(8).ok_or(Error::Overflow)?)
        .ok_or(Error::Truncated)?;
    Ok(u64::from_le_bytes(
        s.try_into().map_err(|_| Error::Truncated)?,
    ))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attribute {
    pub kind: u32,
    pub id: u16,
    pub flags: u16,
    pub name: Vec<u16>,
    pub value: AttributeValue,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttributeValue {
    Resident {
        length: u32,
    },
    StandardInformation {
        flags: u32,
    },
    FileName {
        parent_reference: u64,
        namespace: u8,
        name: Vec<u16>,
    },
    AttributeList {
        entries: Vec<AttributeListEntry>,
    },
    Nonresident {
        lowest_vcn: u64,
        highest_vcn: u64,
        allocated: u64,
        logical: u64,
        runs: Vec<Run>,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttributeListEntry {
    pub kind: u32,
    pub lowest_vcn: u64,
    pub file_reference: u64,
    pub id: u16,
    pub name: Vec<u16>,
}

fn parse_attribute_list(value: &[u8]) -> Result<Vec<AttributeListEntry>, Error> {
    let mut entries = Vec::new();
    let mut p = 0usize;
    while p < value.len() {
        let item = &value[p..];
        let kind = u32_at(item, 0)?;
        let len = usize::from(u16_at(item, 4)?);
        if len < 26 || len > item.len() {
            return Err(Error::InvalidRecord);
        }
        let item = &item[..len];
        let name_len = usize::from(*item.get(6).ok_or(Error::Truncated)?);
        let name_offset = usize::from(*item.get(7).ok_or(Error::Truncated)?);
        let mut name = Vec::with_capacity(name_len);
        for i in 0..name_len {
            name.push(u16_at(item, name_offset + i * 2)?);
        }
        entries.push(AttributeListEntry {
            kind,
            lowest_vcn: u64_at(item, 8)?,
            file_reference: u64_at(item, 16)?,
            id: u16_at(item, 24)?,
            name,
        });
        p += len;
    }
    Ok(entries)
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    pub number: u32,
    pub sequence: u16,
    pub directory: bool,
    pub base_reference: u64,
    pub attributes: Vec<Attribute>,
}

/// Decode a FILE record. Deleted records return `Ok(None)`. Resident payloads
/// are intentionally not exposed except metadata required for indexing.
pub fn decode_record(raw: &[u8], geometry: &Geometry) -> Result<Option<Record>, Error> {
    geometry.validate()?;
    if raw.len() != geometry.bytes_per_record as usize {
        return Err(Error::InvalidRecord);
    }
    if raw.get(..4) != Some(b"FILE") {
        return Err(Error::InvalidSignature);
    }
    let mut b = raw.to_vec();
    let usa = usize::from(u16_at(&b, 4)?);
    let count = usize::from(u16_at(&b, 6)?);
    let sector = geometry.bytes_per_sector as usize;
    if count != b.len() / sector + 1 {
        return Err(Error::InvalidFixup);
    }
    let usa_end = usa
        .checked_add(count.checked_mul(2).ok_or(Error::Overflow)?)
        .ok_or(Error::Overflow)?;
    if usa_end > b.len() {
        return Err(Error::InvalidFixup);
    }
    let tag = u16_at(&b, usa)?;
    for i in 1..count {
        let end = i.checked_mul(sector).ok_or(Error::Overflow)?;
        if u16_at(&b, end - 2)? != tag {
            return Err(Error::InvalidFixup);
        }
        let replacement = u16_at(&b, usa + i * 2)?.to_le_bytes();
        b[end - 2..end].copy_from_slice(&replacement);
    }
    let flags = u16_at(&b, 22)?;
    if flags & 1 == 0 {
        return Ok(None);
    }
    let used = usize::try_from(u32_at(&b, 24)?).map_err(|_| Error::Overflow)?;
    let mut p = usize::from(u16_at(&b, 20)?);
    if used > b.len() || p < 24 || p >= used {
        return Err(Error::InvalidRecord);
    }
    let mut attributes = Vec::new();
    loop {
        let kind = u32_at(b.get(..used).ok_or(Error::InvalidRecord)?, p)?;
        if kind == u32::MAX {
            break;
        }
        let len = usize::try_from(u32_at(&b, p.checked_add(4).ok_or(Error::Overflow)?)?)
            .map_err(|_| Error::Overflow)?;
        let end = p.checked_add(len).ok_or(Error::Overflow)?;
        if len < 24 || end > used {
            return Err(Error::InvalidRecord);
        }
        let a = &b[p..end];
        let nonresident = *a.get(8).ok_or(Error::Truncated)?;
        let name_len = usize::from(*a.get(9).ok_or(Error::Truncated)?);
        let name_offset = usize::from(u16_at(a, 10)?);
        let mut name = Vec::with_capacity(name_len);
        for i in 0..name_len {
            name.push(u16_at(
                a,
                name_offset.checked_add(i * 2).ok_or(Error::Overflow)?,
            )?);
        }
        let value = match nonresident {
            0 => {
                let length = u32_at(a, 16)?;
                let offset = usize::from(u16_at(a, 20)?);
                if offset.checked_add(length as usize).ok_or(Error::Overflow)? > a.len() {
                    return Err(Error::InvalidRecord);
                }
                let value = &a[offset..offset + length as usize];
                match kind {
                    0x10 => AttributeValue::StandardInformation {
                        flags: u32_at(value, 32)?,
                    },
                    0x30 => {
                        let name_len = usize::from(*value.get(64).ok_or(Error::Truncated)?);
                        let namespace = *value.get(65).ok_or(Error::Truncated)?;
                        if namespace > 3 {
                            return Err(Error::InvalidRecord);
                        }
                        let mut name = Vec::with_capacity(name_len);
                        for i in 0..name_len {
                            name.push(u16_at(value, 66 + i * 2)?);
                        }
                        AttributeValue::FileName {
                            parent_reference: u64_at(value, 0)?,
                            namespace,
                            name,
                        }
                    }
                    0x20 => AttributeValue::AttributeList {
                        entries: parse_attribute_list(value)?,
                    },
                    _ => AttributeValue::Resident { length },
                }
            }
            1 => {
                if len < 64 {
                    return Err(Error::InvalidRecord);
                }
                let lowest_vcn = u64_at(a, 16)?;
                let highest_vcn = u64_at(a, 24)?;
                let offset = usize::from(u16_at(a, 32)?);
                let runs = decode_runlist(
                    a.get(offset..).ok_or(Error::InvalidRecord)?,
                    lowest_vcn,
                    geometry.total_clusters,
                )?;
                if runs.is_empty() {
                    // An empty mapping is valid only for an attribute with no clusters.
                    let allocated = u64_at(a, 40)?;
                    if allocated != 0 || highest_vcn.wrapping_add(1) != lowest_vcn {
                        return Err(Error::InvalidRunlistEmpty);
                    }
                } else {
                    let end_vcn = runs
                        .last()
                        .and_then(|r| r.vcn.checked_add(r.clusters))
                        .ok_or(Error::Overflow)?;
                    if highest_vcn.checked_add(1) != Some(end_vcn) {
                        return Err(Error::InvalidRunlistVcn);
                    }
                }
                AttributeValue::Nonresident {
                    lowest_vcn,
                    highest_vcn,
                    allocated: u64_at(a, 40)?,
                    logical: u64_at(a, 48)?,
                    runs,
                }
            }
            _ => return Err(Error::InvalidRecord),
        };
        attributes.push(Attribute {
            kind,
            id: u16_at(a, 14)?,
            flags: u16_at(a, 12)?,
            name,
            value,
        });
        p = end;
    }
    Ok(Some(Record {
        number: u32_at(&b, 44)?,
        sequence: u16_at(&b, 16)?,
        directory: flags & 2 != 0,
        base_reference: u64_at(&b, 32)?,
        attributes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    proptest! {
        #[test]
        fn arbitrary_bytes_are_safe(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let g = Geometry { bytes_per_sector: 512, bytes_per_cluster: 1024, bytes_per_record: 1024, total_clusters: 16, mft_start_lcn: 4, mft_valid_data_length: 2048 };
            let _ = decode_record(&bytes, &g);
            let _ = decode_runlist(&bytes, 0, 16);
        }
    }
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

    fn fixture_record() -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[..4].copy_from_slice(b"FILE");
        b[4..6].copy_from_slice(&48u16.to_le_bytes());
        b[6..8].copy_from_slice(&3u16.to_le_bytes());
        b[16..18].copy_from_slice(&1u16.to_le_bytes());
        b[20..22].copy_from_slice(&56u16.to_le_bytes());
        b[22..24].copy_from_slice(&1u16.to_le_bytes());
        b[24..28].copy_from_slice(&132u32.to_le_bytes());
        b[48..50].copy_from_slice(&0xaabbu16.to_le_bytes());
        b[510..512].copy_from_slice(&0xaabbu16.to_le_bytes());
        b[1022..1024].copy_from_slice(&0xaabbu16.to_le_bytes());
        let a = &mut b[56..128];
        a[..4].copy_from_slice(&0x80u32.to_le_bytes());
        a[4..8].copy_from_slice(&72u32.to_le_bytes());
        a[8] = 1;
        a[24..32].copy_from_slice(&1u64.to_le_bytes());
        a[32..34].copy_from_slice(&64u16.to_le_bytes());
        a[40..48].copy_from_slice(&2048u64.to_le_bytes());
        a[48..56].copy_from_slice(&2048u64.to_le_bytes());
        a[64..71].copy_from_slice(&[0x11, 1, 4, 0x11, 1, 4, 0]);
        b[128..132].copy_from_slice(&u32::MAX.to_le_bytes());
        b
    }

    fn list_fixture(nonresident: bool, duplicate: bool) -> (Memory, Geometry) {
        let geometry = Geometry {
            bytes_per_sector: 512,
            bytes_per_cluster: 1024,
            bytes_per_record: 1024,
            total_clusters: 16,
            mft_start_lcn: 4,
            mft_valid_data_length: 3072,
        };
        let mut list = vec![0u8; 64];
        for i in 0..2 {
            let e = &mut list[i * 32..(i + 1) * 32];
            e[..4].copy_from_slice(&0x80u32.to_le_bytes());
            e[4..6].copy_from_slice(&32u16.to_le_bytes());
            let vcn = if i == 0 || duplicate { 0u64 } else { 2u64 };
            let reference = if i == 0 || duplicate {
                1u64 << 48
            } else {
                (2u64 << 48) | 1
            };
            e[8..16].copy_from_slice(&vcn.to_le_bytes());
            e[16..24].copy_from_slice(&reference.to_le_bytes());
            e[24..26].copy_from_slice(&(if i == 0 || duplicate { 0u16 } else { 1 }).to_le_bytes());
        }
        let mut base = fixture_record();
        base[80..88].copy_from_slice(&1u64.to_le_bytes());
        base[96..104].copy_from_slice(&3072u64.to_le_bytes());
        base[104..112].copy_from_slice(&3072u64.to_le_bytes());
        base[120..127].copy_from_slice(&[0x11, 2, 4, 0, 0, 0, 0]);
        let len = if nonresident { 72 } else { 88 };
        let a = &mut base[128..128 + len];
        a.fill(0);
        a[..4].copy_from_slice(&0x20u32.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[14..16].copy_from_slice(&2u16.to_le_bytes());
        if nonresident {
            a[8] = 1;
            a[32..34].copy_from_slice(&64u16.to_le_bytes());
            a[40..48].copy_from_slice(&1024u64.to_le_bytes());
            a[48..56].copy_from_slice(&64u64.to_le_bytes());
            a[64..68].copy_from_slice(&[0x11, 1, 12, 0]);
        } else {
            a[16..20].copy_from_slice(&64u32.to_le_bytes());
            a[20..22].copy_from_slice(&24u16.to_le_bytes());
            a[24..88].copy_from_slice(&list);
        }
        base[128 + len..132 + len].copy_from_slice(&u32::MAX.to_le_bytes());
        base[24..28].copy_from_slice(&((132 + len) as u32).to_le_bytes());
        let mut child = fixture_record();
        child[16..18].copy_from_slice(&2u16.to_le_bytes());
        child[32..40].copy_from_slice(&(1u64 << 48).to_le_bytes());
        child[44..48].copy_from_slice(&1u32.to_le_bytes());
        child[70..72].copy_from_slice(&1u16.to_le_bytes());
        child[72..80].copy_from_slice(&2u64.to_le_bytes());
        child[80..88].copy_from_slice(&2u64.to_le_bytes());
        child[120..127].copy_from_slice(&[0x11, 1, 10, 0, 0, 0, 0]);
        let mut memory = Memory(vec![0; 16 * 1024]);
        memory.0[4096..5120].copy_from_slice(&base);
        memory.0[5120..6144].copy_from_slice(&child);
        memory.0[12288..12352].copy_from_slice(&list);
        (memory, geometry)
    }

    #[test]
    fn list_bootstrap_and_merge() {
        for nonresident in [false, true] {
            let (mut source, geometry) = list_fixture(nonresident, false);
            let stream = bootstrap_mft(&mut source, geometry).unwrap();
            assert_eq!(stream.runs().len(), 2);
            assert_eq!(stream.runs()[1].lcn, Some(10));
            let mut counters = ReasonCounters::default();
            let merged = stream
                .read_merged_record(&mut source, 0, &mut counters)
                .unwrap()
                .unwrap();
            assert_eq!(
                merged.attributes.iter().filter(|a| a.kind == 0x80).count(),
                2
            );
            assert!(stream.read_record(&mut source, 1).unwrap().is_none());
            assert!(stream
                .read_merged_record(&mut source, 1, &mut counters)
                .unwrap()
                .is_none());
            assert_eq!(counters.rejected(Reason::DuplicateAttribute), 0);
        }
    }

    #[test]
    fn duplicate_list_counts_rejection() {
        let (mut source, geometry) = list_fixture(false, true);
        assert!(matches!(
            bootstrap_mft(&mut source, geometry),
            Err(MftError::DuplicateAttribute)
        ));
        let stream = MftStream::from_runs(
            geometry,
            vec![Run {
                vcn: 0,
                clusters: 2,
                lcn: Some(4),
            }],
            2048,
        )
        .unwrap();
        let mut counters = ReasonCounters::default();
        assert!(matches!(
            stream.read_merged_record(&mut source, 0, &mut counters),
            Err(MftError::DuplicateAttribute)
        ));
        assert_eq!(counters.rejected(Reason::DuplicateAttribute), 1);
        assert_eq!(counters.unresolved(Reason::Incomplete), 0);
    }

    #[test]
    fn unresolved_reference_counted() {
        let (mut source, geometry) = list_fixture(false, false);
        let reference_offset = 4096 + 128 + 24 + 32 + 16;
        source.0[reference_offset..reference_offset + 8]
            .copy_from_slice(&((2u64 << 48) | 3).to_le_bytes());
        assert!(matches!(
            bootstrap_mft(&mut source, geometry),
            Err(MftError::IncompleteMapping)
        ));
        let stream = MftStream::from_runs(
            geometry,
            vec![Run {
                vcn: 0,
                clusters: 2,
                lcn: Some(4),
            }],
            2048,
        )
        .unwrap();
        let mut counters = ReasonCounters::default();
        assert!(matches!(
            stream.read_merged_record(&mut source, 0, &mut counters),
            Err(MftError::IncompleteMapping)
        ));
        assert_eq!(counters.unresolved(Reason::Incomplete), 1);
    }

    #[test]
    fn bootstrap_fragmented_and_stitch_reads() {
        let geometry = Geometry {
            bytes_per_sector: 512,
            bytes_per_cluster: 1024,
            bytes_per_record: 1024,
            total_clusters: 16,
            mft_start_lcn: 4,
            mft_valid_data_length: 2048,
        };
        let mut memory = Memory(vec![0; 16 * 1024]);
        memory.0[4096..5120].copy_from_slice(&fixture_record());
        memory.0[8192..9216].fill(42);
        let stream = bootstrap_mft(&mut memory, geometry).unwrap();
        assert_eq!(stream.runs().len(), 2);
        let mut bytes = [0; 40];
        stream.read_exact_at(&mut memory, 1000, &mut bytes).unwrap();
        assert!(bytes[24..].iter().all(|b| *b == 42));
        assert!(stream.read_record(&mut memory, 0).unwrap().is_some());
        assert!(stream.read_exact_at(&mut memory, 2040, &mut bytes).is_err());
    }
    #[test]
    fn deleted_and_bad_fixup() {
        let g = Geometry {
            bytes_per_sector: 512,
            bytes_per_cluster: 1024,
            bytes_per_record: 1024,
            total_clusters: 16,
            mft_start_lcn: 4,
            mft_valid_data_length: 2048,
        };
        let mut record = fixture_record();
        record[22] = 0;
        assert_eq!(decode_record(&record, &g).unwrap(), None);
        record[510] = 0;
        assert_eq!(decode_record(&record, &g), Err(Error::InvalidFixup));
    }
    #[test]
    fn signed_sparse_fragmented_runs() {
        let runs = decode_runlist(&[0x11, 3, 10, 0x01, 2, 0x11, 1, 0xfd, 0], 0, 100).unwrap();
        assert_eq!(
            runs,
            vec![
                Run {
                    vcn: 0,
                    clusters: 3,
                    lcn: Some(10)
                },
                Run {
                    vcn: 3,
                    clusters: 2,
                    lcn: None
                },
                Run {
                    vcn: 5,
                    clusters: 1,
                    lcn: Some(7)
                }
            ]
        );
    }
    #[test]
    fn rejects_truncated_and_out_of_bounds() {
        assert!(decode_runlist(&[0x11, 1], 0, 100).is_err());
        assert!(decode_runlist(&[0x11, 3, 99, 0], 0, 100).is_err());
    }
    #[test]
    fn variable_geometry() {
        let g = Geometry {
            bytes_per_sector: 4096,
            bytes_per_cluster: 4096,
            bytes_per_record: 4096,
            total_clusters: 100,
            mft_start_lcn: 4,
            mft_valid_data_length: 4096,
        };
        assert!(g.validate().is_ok());
        assert!(decode_record(&vec![0; 4096], &g).is_err());
    }
}

/// Errors reading or reconstructing the MFT stream.
#[derive(Debug)]
pub enum MftError {
    Parse(Error),
    Io(io::Error),
    IncompleteMapping,
    InvalidMapping,
    DuplicateAttribute,
    InvalidReference,
    CyclicReference,
    ResourceLimit,
}
impl fmt::Display for MftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for MftError {}
impl From<Error> for MftError {
    fn from(value: Error) -> Self {
        Self::Parse(value)
    }
}
impl From<io::Error> for MftError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Validated, physically mapped MFT stream. Sparse runs are forbidden for $MFT.
#[derive(Clone, Debug)]
pub struct MftStream {
    geometry: Geometry,
    runs: Vec<Run>,
    length: u64,
}

#[cfg(test)]
mod coalescing_tests {
    use super::*;

    #[test]
    fn adjacent_and_nearby_runs_share_a_physical_read() {
        struct Source {
            bytes: Vec<u8>,
            reads: usize,
        }
        impl BlockSource for Source {
            fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
                self.reads += 1;
                let start = offset as usize;
                out.copy_from_slice(&self.bytes[start..start + out.len()]);
                Ok(())
            }
        }
        let geometry = Geometry {
            bytes_per_sector: 512,
            bytes_per_cluster: 4096,
            bytes_per_record: 1024,
            total_clusters: 100,
            mft_start_lcn: 1,
            mft_valid_data_length: 16 * 4096,
        };
        let runs = vec![
            Run {
                vcn: 0,
                clusters: 4,
                lcn: Some(1),
            },
            Run {
                vcn: 4,
                clusters: 4,
                lcn: Some(5),
            },
            Run {
                vcn: 8,
                clusters: 4,
                lcn: Some(12),
            },
            Run {
                vcn: 12,
                clusters: 4,
                lcn: Some(16),
            },
        ];
        let stream = MftStream::from_runs(geometry, runs.clone(), 16 * 4096).unwrap();
        let mut source = Source {
            bytes: (0..100 * 4096).map(|i| (i / 4096) as u8).collect(),
            reads: 0,
        };
        let mut out = vec![0; 16 * 4096];
        stream.read_exact_at(&mut source, 0, &mut out).unwrap();
        assert_eq!(source.reads, 1);
        for run in runs {
            for cluster in 0..run.clusters {
                assert_eq!(
                    out[((run.vcn + cluster) * 4096) as usize],
                    (run.lcn.unwrap() + cluster) as u8
                );
            }
        }
    }
}
impl MftStream {
    pub fn from_runs(
        geometry: Geometry,
        mut runs: Vec<Run>,
        length: u64,
    ) -> Result<Self, MftError> {
        geometry.validate()?;
        if length == 0 || length > geometry.mft_valid_data_length {
            return Err(MftError::InvalidMapping);
        }
        runs.sort_by_key(|r| r.vcn);
        let mut next = 0u64;
        for r in &runs {
            let lcn = r.lcn.ok_or(MftError::InvalidMapping)?;
            if r.vcn != next
                || r.clusters == 0
                || lcn
                    .checked_add(r.clusters)
                    .filter(|v| *v <= geometry.total_clusters)
                    .is_none()
            {
                return Err(MftError::InvalidMapping);
            }
            next = next
                .checked_add(r.clusters)
                .ok_or(MftError::InvalidMapping)?;
        }
        if next
            .checked_mul(u64::from(geometry.bytes_per_cluster))
            .filter(|n| *n >= length)
            .is_none()
        {
            return Err(MftError::IncompleteMapping);
        }
        Ok(Self {
            geometry,
            runs,
            length,
        })
    }
    pub fn len(&self) -> u64 {
        self.length
    }
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }
    /// Stitch a logical read across mapped extents, never returning partial success.
    pub fn read_exact_at<S: BlockSource>(
        &self,
        source: &mut S,
        offset: u64,
        out: &mut [u8],
    ) -> Result<(), MftError> {
        let end = offset
            .checked_add(out.len() as u64)
            .ok_or(MftError::InvalidMapping)?;
        if end > self.length {
            return Err(MftError::InvalidMapping);
        }
        let cluster = u64::from(self.geometry.bytes_per_cluster);
        let mut pos = offset;
        let mut written = 0usize;
        let mut index = self
            .runs
            .partition_point(|r| r.vcn + r.clusters <= offset / cluster);
        let mut spans = Vec::new();
        while written < out.len() {
            let vcn = pos / cluster;
            let run = self
                .runs
                .get(index)
                .filter(|r| vcn >= r.vcn && vcn - r.vcn < r.clusters)
                .ok_or(MftError::IncompleteMapping)?;
            let within = pos
                .checked_sub(
                    run.vcn
                        .checked_mul(cluster)
                        .ok_or(MftError::InvalidMapping)?,
                )
                .ok_or(MftError::InvalidMapping)?;
            let available = run
                .clusters
                .checked_mul(cluster)
                .and_then(|n| n.checked_sub(within))
                .ok_or(MftError::InvalidMapping)?;
            let n = usize::try_from(available.min((out.len() - written) as u64))
                .map_err(|_| MftError::InvalidMapping)?;
            let physical = run
                .lcn
                .ok_or(MftError::InvalidMapping)?
                .checked_mul(cluster)
                .and_then(|v| v.checked_add(within))
                .ok_or(MftError::InvalidMapping)?;
            spans.push((physical, written, n));
            written += n;
            pos = pos.checked_add(n as u64).ok_or(MftError::InvalidMapping)?;
            index += 1;
        }
        let mut i = 0;
        while i < spans.len() {
            let (start, dest, len) = spans[i];
            let mut physical_end = start
                .checked_add(len as u64)
                .ok_or(MftError::InvalidMapping)?;
            let mut j = i + 1;
            while j < spans.len() {
                let (next, _, n) = spans[j];
                let next_end = next.checked_add(n as u64).ok_or(MftError::InvalidMapping)?;
                // Avoid read amplification for small random record reads. For block reads,
                // bridge nearby forward gaps, but never read more than one 4 MiB block.
                if next < physical_end
                    || (next != physical_end
                        && (out.len() < 64 * 1024 || next - physical_end > 1024 * 1024))
                    || (next_end - start > 4 * 1024 * 1024 && next != physical_end)
                {
                    break;
                }
                physical_end = next_end;
                j += 1;
            }
            let total =
                usize::try_from(physical_end - start).map_err(|_| MftError::InvalidMapping)?;
            let logical_len: usize = spans[i..j].iter().map(|s| s.2).sum();
            if total == logical_len {
                source.read_exact_at(start, &mut out[dest..dest + total])?;
            } else {
                let mut scratch = vec![0; total];
                source.read_exact_at(start, &mut scratch)?;
                for &(physical, dest, len) in &spans[i..j] {
                    let begin = (physical - start) as usize;
                    out[dest..dest + len].copy_from_slice(&scratch[begin..begin + len]);
                }
            }
            i = j;
        }
        Ok(())
    }
    pub fn read_record<S: BlockSource>(
        &self,
        source: &mut S,
        number: u64,
    ) -> Result<Option<Record>, MftError> {
        Ok(self
            .read_raw_record(source, number)?
            .filter(|r| r.base_reference == 0))
    }

    fn read_raw_record<S: BlockSource>(
        &self,
        source: &mut S,
        number: u64,
    ) -> Result<Option<Record>, MftError> {
        let size = self.geometry.bytes_per_record as usize;
        let offset = number
            .checked_mul(size as u64)
            .ok_or(MftError::InvalidMapping)?;
        let mut bytes = vec![0; size];
        self.read_exact_at(source, offset, &mut bytes)?;
        Ok(decode_record(&bytes, &self.geometry)?)
    }
}

/// Bootstrap the MFT mapping using record zero and its reachable extensions.
pub fn bootstrap_mft<S: BlockSource>(
    source: &mut S,
    geometry: Geometry,
) -> Result<MftStream, MftError> {
    geometry.validate()?;
    let physical = geometry
        .mft_start_lcn
        .checked_mul(u64::from(geometry.bytes_per_cluster))
        .ok_or(MftError::InvalidMapping)?;
    let mut bytes = vec![0; geometry.bytes_per_record as usize];
    source.read_exact_at(physical, &mut bytes)?;
    let record = decode_record(&bytes, &geometry)?.ok_or(MftError::InvalidMapping)?;
    if record.number != 0 || record.base_reference != 0 {
        return Err(MftError::InvalidMapping);
    }
    merge::bootstrap(source, geometry, record)
}
