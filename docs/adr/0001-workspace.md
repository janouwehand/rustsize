# ADR 0001: Workspace and concurrency

The workspace separates CLI lifecycle, TUI, platform-independent index,
scanner contracts, NTFS parsing, and Windows API wrappers into six crates.
Core and NTFS prohibit unsafe code; platform FFI is isolated in rustsize-win.

Dedicated threads communicate authoritative batches over bounded channels.
Sends periodically check cancellation, including when a channel is full; scan
events carry a generation so consumers reject stale results after rescan.
The eventual index worker owns all index mutation and publishes bounded,
immutable viewport snapshots at a configurable cadence (initially 10 Hz).
View requests and snapshots may be coalesced, but scan batches are not dropped
except when a scan is cancelled. No async runtime is needed.

Phase 1 supplies the scanner and index primitives; the index worker and UI
integration remain future integration work. Aggregates are provisional and
do not implement the phase 3 accounting contract.
