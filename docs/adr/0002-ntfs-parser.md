# ADR 0002: In-house NTFS metadata parser

The NTFS metadata parser is implemented in-house, independently of Windows I/O,
to support checked parsing and synthetic fixtures on all platforms. Unsafe code
is forbidden in `rustsize-ntfs`; raw-device access belongs exclusively
in the Windows wrapper. No ordinary file payload should be exposed.

This implementation remains incomplete. Bootstrap follows resident attribute
lists and nonresident lists whose complete mapping is present in the base
record, and resolves reachable extension records iteratively. Attribute-list
streams whose own mapping requires extension records are not yet supported;
extension records containing another attribute list are rejected. Counters are
updated by the merged-record reader, not the low-level decoder or bootstrap.
The Windows raw handle uses synchronous reads, which may block on a stalled device;
physical-sector alignment beyond the reported logical sector may be required by
some devices. No hardware or Linux validation has been performed. It must not be
used to claim a complete scan or accounting. Live raw reads are not a snapshot.
