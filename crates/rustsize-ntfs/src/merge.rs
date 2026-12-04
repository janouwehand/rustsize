use super::*;
use std::collections::{BTreeMap, BTreeSet};

const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 65_536;
const REF_MASK: u64 = (1u64 << 48) - 1;

/// Reasons for records that could not be accepted or resolved.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    Malformed,
    Io,
    DuplicateAttribute,
    InvalidReference,
    Cycle,
    Incomplete,
    ResourceLimit,
}
#[derive(Clone, Debug, Default)]
pub struct ReasonCounters {
    rejected: BTreeMap<Reason, u64>,
    unresolved: BTreeMap<Reason, u64>,
}
impl ReasonCounters {
    pub fn rejected(&self, reason: Reason) -> u64 {
        *self.rejected.get(&reason).unwrap_or(&0)
    }
    pub fn unresolved(&self, reason: Reason) -> u64 {
        *self.unresolved.get(&reason).unwrap_or(&0)
    }
    fn count(&mut self, error: &MftError) {
        let reason = match error {
            MftError::Parse(_) | MftError::InvalidMapping => Reason::Malformed,
            MftError::Io(_) => Reason::Io,
            MftError::DuplicateAttribute => Reason::DuplicateAttribute,
            MftError::InvalidReference => Reason::InvalidReference,
            MftError::CyclicReference => Reason::Cycle,
            MftError::IncompleteMapping => Reason::Incomplete,
            MftError::ResourceLimit => Reason::ResourceLimit,
        };
        let map = if matches!(
            reason,
            Reason::Incomplete | Reason::Io | Reason::ResourceLimit
        ) {
            &mut self.unresolved
        } else {
            &mut self.rejected
        };
        let count = map.entry(reason).or_default();
        *count = count.saturating_add(1);
    }
}

fn reference(record: &Record) -> u64 {
    u64::from(record.number) | (u64::from(record.sequence) << 48)
}
fn start_vcn(a: &Attribute) -> u64 {
    match &a.value {
        AttributeValue::Nonresident { lowest_vcn, .. } => *lowest_vcn,
        _ => 0,
    }
}
fn matches_entry(a: &Attribute, e: &AttributeListEntry) -> bool {
    a.kind == e.kind && a.id == e.id && a.name == e.name && start_vcn(a) == e.lowest_vcn
}

fn entries<S: BlockSource>(
    source: &mut S,
    geometry: Geometry,
    record: &Record,
) -> Result<Vec<AttributeListEntry>, MftError> {
    let mut list = Vec::new();
    let mut found = false;
    for a in record.attributes.iter().filter(|a| a.kind == 0x20) {
        if found {
            return Err(MftError::DuplicateAttribute);
        }
        found = true;
        match &a.value {
            AttributeValue::AttributeList { entries } => list.extend(entries.iter().cloned()),
            AttributeValue::Nonresident {
                lowest_vcn: 0,
                logical,
                runs,
                ..
            } if a.flags & 0x8001 == 0 => {
                let size = usize::try_from(*logical).map_err(|_| MftError::ResourceLimit)?;
                if size > MAX_LIST_BYTES {
                    return Err(MftError::ResourceLimit);
                }
                let mut bytes = vec![0; size];
                let mut pos = 0usize;
                let mut expected = 0u64;
                let cluster = u64::from(geometry.bytes_per_cluster);
                for run in runs {
                    if run.vcn != expected || run.clusters == 0 {
                        return Err(MftError::InvalidMapping);
                    }
                    let lcn = run.lcn.ok_or(MftError::InvalidMapping)?;
                    if lcn
                        .checked_add(run.clusters)
                        .filter(|v| *v <= geometry.total_clusters)
                        .is_none()
                    {
                        return Err(MftError::InvalidMapping);
                    }
                    let capacity = run
                        .clusters
                        .checked_mul(cluster)
                        .ok_or(MftError::InvalidMapping)?;
                    let n = usize::try_from(capacity.min((size - pos) as u64))
                        .map_err(|_| MftError::ResourceLimit)?;
                    source.read_exact_at(
                        lcn.checked_mul(cluster).ok_or(MftError::InvalidMapping)?,
                        &mut bytes[pos..pos + n],
                    )?;
                    pos += n;
                    expected = expected
                        .checked_add(run.clusters)
                        .ok_or(MftError::InvalidMapping)?;
                }
                if pos != size {
                    return Err(MftError::IncompleteMapping);
                }
                list = parse_attribute_list(&bytes)?;
            }
            _ => return Err(MftError::IncompleteMapping),
        }
    }
    if list.len() > MAX_ENTRIES {
        return Err(MftError::ResourceLimit);
    }
    let mut ids = BTreeSet::new();
    for e in &list {
        if !ids.insert((e.file_reference, e.id)) {
            return Err(MftError::DuplicateAttribute);
        }
    }
    Ok(list)
}

fn validate_attributes(record: &Record) -> Result<(), MftError> {
    let mut ids = BTreeSet::new();
    for a in &record.attributes {
        if !ids.insert(a.id) {
            return Err(MftError::DuplicateAttribute);
        }
    }
    Ok(())
}
fn validate_ranges(attributes: &[Attribute]) -> Result<(), MftError> {
    for (i, a) in attributes.iter().enumerate() {
        if let AttributeValue::Nonresident {
            lowest_vcn: lo,
            highest_vcn: hi,
            ..
        } = &a.value
        {
            for b in &attributes[..i] {
                if a.kind == b.kind && a.name == b.name {
                    if let AttributeValue::Nonresident {
                        lowest_vcn: blo,
                        highest_vcn: bhi,
                        ..
                    } = &b.value
                    {
                        if lo <= bhi && blo <= hi {
                            return Err(MftError::DuplicateAttribute);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
fn check_extension(base: &Record, child: &Record, expected: u64) -> Result<(), MftError> {
    if reference(child) != expected || child.base_reference != reference(base) {
        return Err(MftError::InvalidReference);
    }
    if child.attributes.iter().any(|a| a.kind == 0x20) {
        return Err(MftError::CyclicReference);
    }
    validate_attributes(child)
}
fn verify_entries(record: &Record, list: &[AttributeListEntry]) -> Result<(), MftError> {
    for e in list
        .iter()
        .filter(|e| e.file_reference == reference(record))
    {
        if record
            .attributes
            .iter()
            .filter(|a| matches_entry(a, e))
            .count()
            != 1
        {
            return Err(MftError::InvalidReference);
        }
    }
    Ok(())
}
fn record_references(
    list: &[AttributeListEntry],
    base: &Record,
) -> Result<BTreeSet<u64>, MftError> {
    let mut refs = BTreeSet::new();
    for e in list {
        if e.file_reference & REF_MASK == u64::from(base.number) {
            if e.file_reference != reference(base) {
                return Err(MftError::InvalidReference);
            }
        } else {
            refs.insert(e.file_reference);
        }
    }
    Ok(refs)
}

impl MftStream {
    /// Resolve a base record's attribute list; extensions are never returned as files.
    /// Callers should use this instead of `read_record` when complete attributes are needed.
    pub fn read_merged_record<S: BlockSource>(
        &self,
        source: &mut S,
        number: u64,
        counters: &mut ReasonCounters,
    ) -> Result<Option<Record>, MftError> {
        let result = self.read_merged_inner(source, number);
        if let Err(e) = &result {
            counters.count(e);
        }
        result
    }
    fn read_merged_inner<S: BlockSource>(
        &self,
        source: &mut S,
        number: u64,
    ) -> Result<Option<Record>, MftError> {
        let Some(mut base) = self.read_raw_record(source, number)? else {
            return Ok(None);
        };
        if base.base_reference != 0 {
            return Ok(None);
        }
        if u64::from(base.number) != number {
            return Err(MftError::InvalidReference);
        }
        validate_attributes(&base)?;
        let list = entries(source, self.geometry, &base)?;
        verify_entries(&base, &list)?;
        for r in record_references(&list, &base)? {
            let end = (r & REF_MASK)
                .checked_add(1)
                .and_then(|n| n.checked_mul(u64::from(self.geometry.bytes_per_record)))
                .ok_or(MftError::InvalidReference)?;
            if end > self.length {
                return Err(MftError::IncompleteMapping);
            }
            let child = self
                .read_raw_record(source, r & REF_MASK)?
                .ok_or(MftError::IncompleteMapping)?;
            check_extension(&base, &child, r)?;
            verify_entries(&child, &list)?;
            for a in child.attributes {
                if list
                    .iter()
                    .any(|e| e.file_reference == r && matches_entry(&a, e))
                {
                    base.attributes.push(a);
                }
            }
        }
        validate_ranges(&base.attributes)?;
        Ok(Some(base))
    }
}

pub(super) fn bootstrap<S: BlockSource>(
    source: &mut S,
    geometry: Geometry,
    base: Record,
) -> Result<MftStream, MftError> {
    validate_attributes(&base)?;
    let list = entries(source, geometry, &base)?;
    verify_entries(&base, &list)?;
    let mut pending = record_references(&list, &base)?;
    let mut attributes = base.attributes.clone();
    let initial = attributes
        .iter()
        .find(|a| a.kind == 0x80 && a.name.is_empty() && start_vcn(a) == 0)
        .ok_or(MftError::IncompleteMapping)?;
    let length = match &initial.value {
        AttributeValue::Nonresident { logical, .. } if initial.flags & 0x8001 == 0 => {
            (*logical).min(geometry.mft_valid_data_length)
        }
        _ => return Err(MftError::InvalidMapping),
    };
    for _ in 0..=MAX_ENTRIES {
        validate_ranges(&attributes)?;
        let mut runs = Vec::new();
        for a in attributes
            .iter()
            .filter(|a| a.kind == 0x80 && a.name.is_empty())
        {
            if a.flags & 0x8001 != 0 {
                return Err(MftError::InvalidMapping);
            }
            match &a.value {
                AttributeValue::Nonresident { runs: part, .. } => runs.extend(part.iter().copied()),
                _ => return Err(MftError::InvalidMapping),
            }
        }
        runs.sort_by_key(|r| r.vcn);
        let mut contiguous = Vec::new();
        let mut next = 0u64;
        for run in &runs {
            if run.vcn < next {
                return Err(MftError::DuplicateAttribute);
            }
            if run.vcn != next {
                break;
            }
            next = next
                .checked_add(run.clusters)
                .ok_or(MftError::InvalidMapping)?;
            contiguous.push(*run);
        }
        let mapped = next
            .checked_mul(u64::from(geometry.bytes_per_cluster))
            .ok_or(MftError::InvalidMapping)?
            .min(length);
        if mapped == 0 {
            return Err(MftError::IncompleteMapping);
        }
        let partial = MftStream::from_runs(geometry, contiguous, mapped)?;
        if pending.is_empty() {
            return MftStream::from_runs(geometry, runs, length);
        }
        let mut progressed = false;
        for r in pending.clone() {
            let end = (r & REF_MASK)
                .checked_add(1)
                .and_then(|n| n.checked_mul(u64::from(geometry.bytes_per_record)))
                .ok_or(MftError::InvalidReference)?;
            if end > mapped {
                continue;
            }
            let child = partial
                .read_raw_record(source, r & REF_MASK)?
                .ok_or(MftError::IncompleteMapping)?;
            check_extension(&base, &child, r)?;
            verify_entries(&child, &list)?;
            for a in child.attributes {
                if list
                    .iter()
                    .any(|e| e.file_reference == r && matches_entry(&a, e))
                {
                    attributes.push(a);
                }
            }
            pending.remove(&r);
            progressed = true;
        }
        if !progressed {
            return Err(MftError::IncompleteMapping);
        }
    }
    Err(MftError::ResourceLimit)
}
