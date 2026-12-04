//! Records are counted once, at the non-DOS name with the lowest parent record
//! number, then lexicographically lowest name. Other names contribute zero.
#![forbid(unsafe_code)]

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EntryId {
    pub volume: u64,
    pub record: u64,
    pub sequence: u16,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DirEntryData {
    pub id: EntryId,
    pub parent: Option<EntryId>,
    pub name: String,
    pub is_dir: bool,
    pub logical_size: u64,
    pub allocated_size: u64,
    /// True when physical allocation cannot be determined reliably.
    pub alloc_unknown: bool,
    pub is_reparse: bool,
    pub is_metadata: bool,
    pub links: u32,
    pub ads_count: u32,
    pub namespace: u8,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Aggregate {
    pub logical_size: u64,
    pub allocated_size: u64,
    pub files: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewRow {
    pub entry: DirEntryData,
    pub aggregate: Aggregate,
    /// Stable index of this name within the index. One record can have several
    /// names (hardlinks, DOS aliases), so this disambiguates the rows of a
    /// single [`EntryId`].
    pub name_index: usize,
    /// True for a noncanonical hardlink name; DOS aliases are separate.
    pub is_link: bool,
    pub is_alias: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewportSnapshot {
    pub parent: Option<EntryId>,
    pub rows: Vec<ViewRow>,
    pub unresolved: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LargestFile {
    pub id: EntryId,
    pub name_index: usize,
    /// Path relative to the ranking root, components joined with `\`.
    pub path: String,
    pub logical_size: u64,
    pub allocated_size: u64,
}

/// One search result: canonical name, path relative to the search root and
/// attributed sizes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub id: EntryId,
    pub name_index: usize,
    pub name: String,
    /// Path relative to the ranking root, components joined with `\`.
    pub path: String,
    pub is_dir: bool,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub files: u64,
}

/// Case-insensitive glob limited to the `*` wildcard, matching a single name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamePattern {
    pattern: Vec<char>,
}

impl NamePattern {
    pub fn new(pattern: impl AsRef<str>) -> Self {
        Self {
            pattern: pattern.as_ref().to_lowercase().chars().collect(),
        }
    }

    pub fn matches(&self, name: &str) -> bool {
        let text: Vec<char> = name.to_lowercase().chars().collect();
        glob_matches(&self.pattern, &text)
    }
}

/// Parse a user query: one or more `*` globs separated by `;`. Empty entries
/// are ignored, so `*.jpg;; *.png` searches both extensions.
pub fn parse_patterns(input: &str) -> Result<Vec<NamePattern>, String> {
    let patterns: Vec<NamePattern> = input
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(NamePattern::new)
        .collect();
    if patterns.is_empty() {
        Err("Enter a search pattern".to_string())
    } else {
        Ok(patterns)
    }
}

/// Classic two-pointer glob match with backtracking on `*`.
fn glob_matches(pattern: &[char], text: &[char]) -> bool {
    let (mut pattern_index, mut text_index) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_text_index = 0usize;
    while text_index < text.len() {
        if pattern_index < pattern.len() && pattern[pattern_index] == text[text_index] {
            pattern_index += 1;
            text_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star = Some(pattern_index);
            star_text_index = text_index;
            pattern_index += 1;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            star_text_index += 1;
            text_index = star_text_index;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

#[derive(Default)]
pub struct TreeIndex {
    entries: HashMap<EntryId, DirEntryData>,
    names: Vec<DirEntryData>,
    record_names: HashMap<EntryId, Vec<usize>>,
    canonical: HashMap<EntryId, usize>,
    children: HashMap<Option<EntryId>, Vec<usize>>,
    unresolved: HashMap<EntryId, Vec<usize>>,
    unresolved_len: usize,
    aggregates: HashMap<EntryId, Aggregate>,
    attached_parent: HashMap<EntryId, EntryId>,
}

impl TreeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a name entry; duplicate names are ignored.
    pub fn insert(&mut self, entry: DirEntryData) {
        let id = entry.id;
        if self.record_names.get(&id).is_some_and(|rows| {
            rows.iter().any(|row| {
                let e = &self.names[*row];
                e.parent == entry.parent && e.name == entry.name && e.namespace == entry.namespace
            })
        }) {
            return;
        }
        let parent = entry.parent;
        let first = !self.entries.contains_key(&id);
        if first {
            self.aggregates.insert(
                id,
                Aggregate {
                    logical_size: if entry.is_dir { entry.logical_size } else { 0 },
                    allocated_size: if entry.is_dir {
                        if entry.alloc_unknown {
                            0
                        } else {
                            entry.allocated_size
                        }
                    } else {
                        0
                    },
                    files: 0,
                },
            );
            self.entries.insert(id, entry.clone());
        }
        let row = self.names.len();
        self.names.push(entry.clone());
        self.record_names.entry(id).or_default().push(row);
        if entry.namespace != 2 {
            let key = |e: &DirEntryData| {
                (
                    e.parent.map_or(0, |p| p.record),
                    e.name.clone(),
                    e.namespace,
                )
            };
            let replace = self
                .canonical
                .get(&id)
                .is_none_or(|old| key(&entry) < key(&self.names[*old]));
            if replace {
                if let Some(old) = self.canonical.insert(id, row) {
                    if let Some(old_parent) = self.attached_parent.remove(&id) {
                        self.propagate(old_parent, &self.aggregates[&id].clone(), false);
                    }
                    let _ = old;
                }
                if !entry.is_dir && self.aggregates[&id].files == 0 {
                    self.aggregates.insert(
                        id,
                        Aggregate {
                            logical_size: entry.logical_size,
                            allocated_size: if entry.alloc_unknown {
                                0
                            } else {
                                entry.allocated_size
                            },
                            files: 1,
                        },
                    );
                }
            }
        }
        if let Some(parent_id) = parent {
            if !self.entries.contains_key(&parent_id) {
                self.unresolved.entry(parent_id).or_default().push(row);
                self.unresolved_len += 1;
            } else {
                self.attach(parent_id, row);
            }
        } else {
            self.children.entry(None).or_default().push(row);
        }
        if let Some(waiting) = self.unresolved.remove(&id) {
            self.unresolved_len -= waiting.len();
            for child in waiting {
                self.attach(id, child);
            }
        }
    }

    fn attach(&mut self, parent: EntryId, row: usize) {
        let child = self.names[row].id;
        if self.canonical.get(&child) != Some(&row) {
            self.children.entry(Some(parent)).or_default().push(row);
            return;
        }
        let mut current = Some(parent);
        let mut ancestors = Vec::new();
        while let Some(id) = current {
            if id == child || ancestors.contains(&id) {
                self.unresolved.entry(parent).or_default().push(row);
                self.unresolved_len += 1;
                return;
            }
            ancestors.push(id);
            current = self.attached_parent.get(&id).copied();
        }
        self.propagate(parent, &self.aggregates[&child].clone(), true);
        self.children.entry(Some(parent)).or_default().push(row);
        self.attached_parent.insert(child, parent);
    }

    fn propagate(&mut self, parent: EntryId, aggregate: &Aggregate, add: bool) {
        let mut current = Some(parent);
        while let Some(id) = current {
            let total = self.aggregates.get_mut(&id).expect("indexed ancestor");
            if add {
                total.logical_size = total.logical_size.saturating_add(aggregate.logical_size);
                total.allocated_size = total
                    .allocated_size
                    .saturating_add(aggregate.allocated_size);
                total.files = total.files.saturating_add(aggregate.files);
            } else {
                total.logical_size = total.logical_size.saturating_sub(aggregate.logical_size);
                total.allocated_size = total
                    .allocated_size
                    .saturating_sub(aggregate.allocated_size);
                total.files = total.files.saturating_sub(aggregate.files);
            }
            current = self.attached_parent.get(&id).copied();
        }
    }

    pub fn unresolved_count(&self) -> usize {
        self.unresolved_len
    }


    pub fn get(&self, id: EntryId) -> Option<&DirEntryData> {
        self.entries.get(&id)
    }

    /// Resolve a child directory by its long or 8.3 name. Unlike [`Self::snapshot`],
    /// this also matches aliases that are hidden from the viewport because a
    /// real name of the same record is present.
    pub fn child_dir_by_name(&self, parent: Option<EntryId>, name: &str) -> Option<EntryId> {
        self.children
            .get(&parent)?
            .iter()
            .filter_map(|row| self.names.get(*row))
            .find(|entry| entry.is_dir && entry.name.eq_ignore_ascii_case(name))
            .map(|entry| entry.id)
    }

    /// True when this DOS 8.3 name duplicates a real name of the same record in
    /// the same directory. Alias-only names are not duplicates and stay visible.
    fn is_duplicate_alias(&self, entry: &DirEntryData) -> bool {
        entry.namespace == 2
            && self.record_names.get(&entry.id).is_some_and(|rows| {
                rows.iter().any(|row| {
                    let other = &self.names[*row];
                    other.namespace != 2 && other.parent == entry.parent
                })
            })
    }

    /// Copies only the requested page, using incrementally maintained aggregates.
    pub fn snapshot(
        &self,
        parent: Option<EntryId>,
        offset: usize,
        limit: usize,
    ) -> ViewportSnapshot {
        let rows = self
            .children
            .get(&parent)
            .into_iter()
            .flatten()
            .filter_map(|row| self.names.get(*row).map(|entry| (*row, entry)))
            // A DOS alias is the same directory entry under its 8.3 name. Hide
            // it when the real name sits in the same directory; keep it when
            // it is the only name (a genuinely distinct short-only name).
            .filter(|(_, entry)| !self.is_duplicate_alias(entry))
            .skip(offset)
            .take(limit)
            .map(|(row, entry)| ViewRow {
                entry: entry.clone(),
                aggregate: if self.canonical.get(&entry.id) == Some(&row) {
                    self.aggregate(entry.id)
                } else {
                    Aggregate::default()
                },
                name_index: row,
                is_link: entry.namespace != 2 && self.canonical.get(&entry.id) != Some(&row),
                is_alias: entry.namespace == 2,
            })
            .collect();
        ViewportSnapshot {
            parent,
            rows,
            unresolved: self.unresolved_count(),
        }
    }

    pub fn aggregate(&self, id: EntryId) -> Aggregate {
        self.aggregates.get(&id).cloned().unwrap_or_default()
    }

    /// Rank canonical files by size, scoped to `root` when given. Hardlink and
    /// DOS-alias rows are excluded so a file is listed once. Ties break by
    /// entry identity for deterministic output.
    pub fn largest_files(
        &self,
        root: Option<EntryId>,
        limit: usize,
        by_allocated: bool,
    ) -> Vec<LargestFile> {
        if limit == 0 {
            return Vec::new();
        }
        let mut candidates: Vec<(u64, EntryId, usize)> = Vec::new();
        for (&id, entry) in &self.entries {
            if entry.is_dir {
                continue;
            }
            let Some(&row) = self.canonical.get(&id) else {
                continue;
            };
            if let Some(root) = root {
                if !self.reaches(id, root) {
                    continue;
                }
            }
            let value = if by_allocated {
                if entry.alloc_unknown {
                    0
                } else {
                    entry.allocated_size
                }
            } else {
                entry.logical_size
            };
            candidates.push((value, id, row));
        }
        // Descending by value, then ascending by id; `select_nth_unstable_by`
        // keeps the best `limit` without a full sort.
        let cmp = |a: &(u64, EntryId, usize), b: &(u64, EntryId, usize)| {
            b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
        };
        if candidates.len() > limit {
            candidates.select_nth_unstable_by(limit, cmp);
            candidates.truncate(limit);
        }
        candidates.sort_by(cmp);
        candidates
            .into_iter()
            .map(|(_, id, row)| {
                let entry = self.entries.get(&id).expect("ranked entry exists");
                LargestFile {
                    id,
                    name_index: row,
                    path: self.relative_path(id, root),
                    logical_size: entry.logical_size,
                    allocated_size: if entry.alloc_unknown {
                        0
                    } else {
                        entry.allocated_size
                    },
                }
            })
            .collect()
    }

    /// Search canonical names under `root` for any of `patterns`. Returns the
    /// best `limit` hits ranked by `max(logical, allocated)` plus the total
    /// number of matches, so callers can say how much was truncated.
    pub fn search(
        &self,
        root: Option<EntryId>,
        patterns: &[NamePattern],
        limit: usize,
    ) -> (Vec<SearchHit>, usize) {
        if patterns.is_empty() {
            return (Vec::new(), 0);
        }
        let mut candidates: Vec<(u64, EntryId, usize)> = Vec::new();
        let mut total = 0usize;
        for (&id, entry) in &self.entries {
            let Some(&row) = self.canonical.get(&id) else {
                continue;
            };
            if !patterns
                .iter()
                .any(|pattern| pattern.matches(&self.names[row].name))
            {
                continue;
            }
            if let Some(root) = root {
                if !self.reaches(id, root) {
                    continue;
                }
            }
            total += 1;
            let aggregate = self.aggregate(id);
            let (logical, allocated) = if entry.is_dir {
                (aggregate.logical_size, aggregate.allocated_size)
            } else {
                (
                    entry.logical_size,
                    if entry.alloc_unknown {
                        0
                    } else {
                        entry.allocated_size
                    },
                )
            };
            candidates.push((logical.max(allocated), id, row));
        }
        if limit == 0 {
            return (Vec::new(), total);
        }
        let cmp = |a: &(u64, EntryId, usize), b: &(u64, EntryId, usize)| {
            b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
        };
        if candidates.len() > limit {
            candidates.select_nth_unstable_by(limit, cmp);
            candidates.truncate(limit);
        }
        candidates.sort_by(cmp);
        let hits = candidates
            .into_iter()
            .map(|(_, id, row)| {
                let entry = self.entries.get(&id).expect("searched entry exists");
                let aggregate = self.aggregate(id);
                SearchHit {
                    id,
                    name_index: row,
                    name: entry.name.clone(),
                    path: self.relative_path(id, root),
                    is_dir: entry.is_dir,
                    logical_size: if entry.is_dir {
                        aggregate.logical_size
                    } else {
                        entry.logical_size
                    },
                    allocated_size: if entry.is_dir {
                        aggregate.allocated_size
                    } else if entry.alloc_unknown {
                        0
                    } else {
                        entry.allocated_size
                    },
                    files: if entry.is_dir { aggregate.files } else { 1 },
                }
            })
            .collect();
        (hits, total)
    }

    fn reaches(&self, id: EntryId, root: EntryId) -> bool {
        let mut current = Some(id);
        while let Some(node) = current {
            if node == root {
                return true;
            }
            current = self.attached_parent.get(&node).copied();
        }
        false
    }

    fn relative_path(&self, id: EntryId, root: Option<EntryId>) -> String {
        let mut parts = Vec::new();
        let mut current = Some(id);
        while let Some(node) = current {
            if Some(node) == root {
                break;
            }
            if let Some(&row) = self.canonical.get(&node) {
                parts.push(self.names[row].name.clone());
            }
            current = self.attached_parent.get(&node).copied();
        }
        parts.reverse();
        parts.join("\\")
    }

    /// Recompute totals independently from record contributions and attached parent chains.
    pub fn aggregate_mismatches(&self) -> Vec<(EntryId, Aggregate, Aggregate)> {
        let mut totals: HashMap<EntryId, Aggregate> = self
            .entries
            .keys()
            .map(|&id| (id, Aggregate::default()))
            .collect();
        for (&id, entry) in &self.entries {
            let counted = entry.is_dir || self.canonical.contains_key(&id);
            if !counted {
                continue;
            }
            let contribution = Aggregate {
                logical_size: entry.logical_size,
                allocated_size: if entry.alloc_unknown {
                    0
                } else {
                    entry.allocated_size
                },
                files: u64::from(!entry.is_dir),
            };
            let mut current = Some(id);
            while let Some(node) = current {
                let total = totals.get_mut(&node).expect("attached record exists");
                total.logical_size = total.logical_size.saturating_add(contribution.logical_size);
                total.allocated_size = total
                    .allocated_size
                    .saturating_add(contribution.allocated_size);
                total.files = total.files.saturating_add(contribution.files);
                current = self.attached_parent.get(&node).copied();
            }
        }
        totals
            .into_iter()
            .filter_map(|(id, computed)| {
                let incremental = self.aggregate(id);
                (incremental != computed).then_some((id, incremental, computed))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(record: u64) -> EntryId {
        EntryId {
            volume: 1,
            record,
            sequence: 1,
        }
    }
    fn entry(record: u64, parent: Option<u64>) -> DirEntryData {
        DirEntryData {
            id: id(record),
            parent: parent.map(id),
            name: record.to_string(),
            is_dir: record != 3,
            logical_size: if record == 3 { 10 } else { 0 },
            allocated_size: if record == 3 { 16 } else { 0 },
            alloc_unknown: false,
            is_reparse: false,
            is_metadata: false,
            links: 1,
            ads_count: 0,
            namespace: 0,
        }
    }
    #[test]
    fn resolves_out_of_order() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(3, Some(2)));
        tree.insert(entry(2, Some(1)));
        assert_eq!(tree.unresolved_count(), 1);
        tree.insert(entry(1, None));
        assert_eq!(tree.unresolved_count(), 0);
        assert_eq!(tree.aggregate(id(1)).allocated_size, 16);
        assert_eq!(tree.snapshot(Some(id(2)), 0, 1).rows[0].entry.id, id(3));
    }
    #[test]
    fn missing_parent_is_not_a_root() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(3, Some(42)));
        assert_eq!(tree.unresolved_count(), 1);
        assert!(tree.snapshot(None, 0, 10).rows.is_empty());
    }

    #[test]
    fn hardlink_switch_and_alias_are_attributed_once() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        tree.insert(entry(2, Some(1)));
        tree.insert(entry(4, Some(1)));
        tree.insert(entry(3, Some(4)));
        assert_eq!(tree.aggregate(id(4)).files, 1);
        let mut link = entry(3, Some(2));
        link.name = "link".into();
        tree.insert(link.clone());
        assert_eq!(tree.aggregate(id(4)).files, 0);
        assert_eq!(tree.aggregate(id(2)).files, 1);
        assert_eq!(tree.aggregate(id(1)).allocated_size, 16);
        assert!(tree.snapshot(Some(id(4)), 0, 10).rows[0].is_link);
        link.namespace = 2;
        link.name = "LINK~1".into();
        tree.insert(link);
        let rows = tree.snapshot(Some(id(2)), 0, 10).rows;
        assert_eq!(rows.len(), 1, "the duplicate 8.3 alias is hidden");
        assert!(!rows[0].is_link);
        assert!(!rows[0].is_alias);
        assert_eq!(rows[0].entry.name, "link");
        assert_eq!(tree.aggregate(id(2)).allocated_size, 16);
        assert_eq!(tree.aggregate(id(1)).allocated_size, 16);
    }

    #[test]
    fn dos_alias_name_does_not_double_count_a_directory() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        let mut long = entry(2, Some(1));
        long.name = "Program Files (x86)".into();
        tree.insert(long);
        let mut alias = entry(2, Some(1));
        alias.name = "PROGRA~2".into();
        alias.namespace = 2;
        tree.insert(alias);
        tree.insert(entry(3, Some(2)));

        // The directory's bytes are attributed to its record once, not once per
        // FILE_NAME attribute.
        assert_eq!(tree.aggregate(id(1)).allocated_size, 16);
        let rows = tree.snapshot(Some(id(1)), 0, 10).rows;
        assert_eq!(rows.len(), 1, "the duplicate 8.3 alias is hidden");
        assert!(!rows[0].is_alias);
        assert_eq!(rows[0].entry.name, "Program Files (x86)");
        assert_eq!(rows[0].name_index, 1);
        assert_eq!(
            rows.iter()
                .map(|row| row.aggregate.allocated_size)
                .sum::<u64>(),
            16
        );
        // Path lookups still accept the hidden 8.3 name.
        assert_eq!(tree.child_dir_by_name(Some(id(1)), "progra~2"), Some(id(2)));
    }

    #[test]
    fn short_name_without_long_counterpart_stays_visible() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        let mut short_only = entry(4, Some(1));
        short_only.name = "SHORT~1.TXT".into();
        short_only.namespace = 2;
        tree.insert(short_only);

        let rows = tree.snapshot(Some(id(1)), 0, 10).rows;
        assert_eq!(rows.len(), 1, "a short-only name is a real directory entry");
        assert!(rows[0].is_alias);
        assert_eq!(rows[0].entry.name, "SHORT~1.TXT");
    }

    #[test]
    fn reverse_arrival_has_same_aggregates() {
        let mut link = entry(3, Some(4));
        link.name = "other".into();
        let entries = [
            entry(1, None),
            entry(2, Some(1)),
            entry(4, Some(1)),
            entry(3, Some(2)),
            link,
        ];
        let mut forward = TreeIndex::new();
        let mut reverse = TreeIndex::new();
        for item in &entries {
            forward.insert(item.clone());
        }
        for item in entries.iter().rev() {
            reverse.insert(item.clone());
        }
        for record in [1, 2, 3, 4] {
            assert_eq!(forward.aggregate(id(record)), reverse.aggregate(id(record)));
        }
        assert_eq!(reverse.unresolved_count(), 0);
    }

    #[test]
    fn verification_detects_mismatch_and_unknown_allocation() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        let mut file = entry(3, Some(1));
        file.alloc_unknown = true;
        tree.insert(file);
        assert_eq!(tree.aggregate(id(1)).allocated_size, 0);
        assert!(tree.aggregate_mismatches().is_empty());
        tree.aggregates.get_mut(&id(1)).unwrap().logical_size += 1;
        let mismatches = tree.aggregate_mismatches();
        assert_eq!(mismatches.len(), 1);
        assert_eq!(mismatches[0].1.logical_size, 11);
        assert_eq!(mismatches[0].2.logical_size, 10);
    }

    fn file(record: u64, parent: u64, name: &str, logical: u64, allocated: u64) -> DirEntryData {
        DirEntryData {
            id: id(record),
            parent: Some(id(parent)),
            name: name.into(),
            is_dir: false,
            logical_size: logical,
            allocated_size: allocated,
            ..Default::default()
        }
    }

    #[test]
    fn largest_files_ranks_canonical_files_by_metric() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        tree.insert(file(2, 1, "small.bin", 10, 4096));
        tree.insert(file(3, 1, "large.bin", 100, 8192));
        tree.insert(file(4, 1, "mid.bin", 50, 16384));

        let by_alloc = tree.largest_files(Some(id(1)), 10, true);
        assert_eq!(
            by_alloc.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["mid.bin", "large.bin", "small.bin"]
        );
        let by_logical = tree.largest_files(Some(id(1)), 10, false);
        assert_eq!(by_logical[0].path, "large.bin");
        assert_eq!(by_logical[0].logical_size, 100);
        assert_eq!(by_logical[0].allocated_size, 8192);
    }

    #[test]
    fn largest_files_excludes_links_and_out_of_scope() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        tree.insert(entry(2, Some(1)));
        tree.insert(file(3, 1, "big.bin", 1000, 1000));
        tree.insert(file(4, 2, "nested.bin", 2000, 2000));
        tree.insert(file(5, 1, "outside.bin", 5000, 5000));
        // Same record under another name is a link, not a second ranking row.
        let mut link = file(3, 1, "big-link.bin", 1000, 1000);
        link.namespace = 1;
        link.name = "a-first.bin".into();
        tree.insert(link);

        let scoped = tree.largest_files(Some(id(2)), 10, true);
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].path, "nested.bin");

        let all = tree.largest_files(None, 10, true);
        assert_eq!(all.len(), 3, "the extra hardlink name is not ranked twice");
        assert_eq!(
            all.iter().filter(|f| f.id == id(3)).count(),
            1,
            "a record appears once"
        );
    }

    #[test]
    fn patterns_are_case_insensitive_wildcards() {
        let pattern = NamePattern::new("*.JPG");
        assert!(pattern.matches("holiday.jpg"));
        assert!(pattern.matches("HOLIDAY.JPG"));
        assert!(!pattern.matches("holiday.png"));

        let pattern = NamePattern::new("*ano*.p*");
        assert!(pattern.matches("piano.png"));
        assert!(pattern.matches("Piano.PSD"));
        assert!(!pattern.matches("piano"));

        let pattern = NamePattern::new("report*");
        assert!(pattern.matches("report"));
        assert!(pattern.matches("report-2026.pdf"));
        assert!(!pattern.matches("my-report.pdf"));
    }

    #[test]
    fn query_splits_on_semicolons_and_ignores_blanks() {
        let patterns = parse_patterns(" *.jpg ; ;*ano*.p* ").unwrap();
        assert_eq!(patterns.len(), 2);
        assert!(patterns.iter().any(|p| p.matches("photo.jpg")));
        assert!(patterns.iter().any(|p| p.matches("piano.pcx")));
        assert_eq!(
            parse_patterns(" ; ; "),
            Err("Enter a search pattern".to_string())
        );
    }

    #[test]
    fn search_matches_names_and_scopes_to_root() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        tree.insert(entry(2, Some(1)));
        tree.insert(file(3, 1, "photo.jpg", 10, 4096));
        tree.insert(file(4, 2, "nested.jpg", 20, 8192));
        tree.insert(file(5, 1, "photo.png", 30, 12288));
        tree.insert(file(6, 1, "notes.txt", 40, 4096));

        let patterns = parse_patterns("*.jpg").unwrap();
        let (all, total) = tree.search(None, &patterns, 10);
        assert_eq!(total, 2);
        assert_eq!(
            all.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(),
            ["1\\2\\nested.jpg", "1\\photo.jpg"]
        );

        let (scoped, total) = tree.search(Some(id(2)), &patterns, 10);
        assert_eq!(total, 1);
        assert_eq!(scoped[0].path, "nested.jpg");

        let multiple = parse_patterns("*.jpg;*.png").unwrap();
        assert_eq!(tree.search(Some(id(1)), &multiple, 10).1, 3);
    }

    #[test]
    fn search_reports_total_when_truncated_and_skips_links() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        for record in 2..=6 {
            tree.insert(file(record, 1, &format!("f{record}.jpg"), 10, 10));
        }
        let mut link = file(2, 1, "z-link.jpg", 10, 10);
        link.namespace = 1;
        tree.insert(link);

        let patterns = parse_patterns("*.jpg").unwrap();
        let (hits, total) = tree.search(Some(id(1)), &patterns, 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(total, 5, "a hardlink name is not a separate result");
    }

    #[test]
    fn largest_files_respects_limit_and_is_deterministic() {
        let mut tree = TreeIndex::new();
        tree.insert(entry(1, None));
        for record in 2..=6 {
            tree.insert(file(record, 1, &format!("f{record}"), 100, 100));
        }
        let top = tree.largest_files(Some(id(1)), 3, true);
        assert_eq!(top.len(), 3);
        assert_eq!(
            top.iter().map(|f| f.id).collect::<Vec<_>>(),
            [id(2), id(3), id(4)]
        );
        assert!(tree.largest_files(Some(id(1)), 0, true).is_empty());
    }
}
