# ADR 0004: File-record accounting

Count each file record once within the scan scope. Attribute it to the
non-DOS name with the lowest parent record number, breaking ties by
lexicographic name (and then namespace for identical names). Other hardlink
names and DOS namespace 2 aliases remain visible but contribute zero.
Canonical attribution can change as names arrive; aggregate deltas move
between ancestor chains.

Logical size includes the unnamed $DATA stream and each distinct named $DATA
stream once, including streams whose extents are in extension records. ADS
count is the number of distinct named streams, not the number of extents.
Allocated size is derived from validated physical runs; sparse holes contribute
zero and resident data consumes no separate clusters.

Where physical allocation is not reliably known, including unsupported
attribute flags and reparse-backed files that might use WOF or deduplication,
the entry is marked allocation-unknown. Its allocation is excluded from
allocated totals rather than estimated from logical size; consumers must
present such totals as partial and the entry as unknown.
