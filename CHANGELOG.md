# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-04

First public release.

### Added

- Read-only MFT scanning of NTFS volumes, with live partial results while the
  scan runs.
- Filesystem traversal engine as a fallback when raw volume access is denied.
- `--engine` option (`auto`, `mft`, `traversal`) and `--metric` option
  (`allocated`, `logical`).
- Logical and allocated size accounting, with unknown-allocation tracking for
  files whose on-disk size cannot be determined reliably.
- Volume picker (`V`) listing mounted volumes and their filesystems, without
  starting a scan automatically.
- Hierarchical browser with keyboard navigation, sorting (`S`), and switching
  between logical and allocated sizes (`M`).
- Wildcard search (`/`) across the scanned tree.
- Largest-files view (`L`).
- Per-item action menu (`O`): reveal in Explorer, open, details, and copy path.
- Diagnostics view (`D`) reporting skipped and unresolved records.
- Rescan (`R`) and in-app help (`?`).
- `--benchmark` option for traversal scans, printing statistics as JSON.
- Architecture decision records in `docs/adr/`.

### Known limitations

- The NTFS parser does not yet support attribute-list streams whose mapping
  requires extension records.
- The index is a live view of a changing disk, not a snapshot.
- `--benchmark` does not support the MFT engine yet.
- Raw volume access normally requires an elevated terminal.
- Validated on a limited set of systems only.
