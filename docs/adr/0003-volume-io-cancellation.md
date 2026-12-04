# ADR 0003: Cancellable volume reads

Use a separate read-only overlapped volume handle for the additive cancellable
read API. The existing synchronous `BlockSource` API remains unchanged.
An event is waited on in 25 ms intervals; on cancellation, `CancelIoEx`
requests cancellation of the specific `OVERLAPPED`. The worker then calls
`GetOverlappedResult` with waiting enabled, even if cancellation raced with
completion. A cancelled call returns `VolumeError::Cancelled`.

The buffer, event, file handle and `OVERLAPPED` remain alive and stationary
until the kernel reports final completion, including after a cancellation
request. `CancelIoEx` is only a request, not proof of completion; releasing
those resources earlier is unsound. Handles are owned by RAII wrappers.

Normal local I/O should observe the cancellation request within 250 ms and
join within 2 seconds. These are not hard guarantees: opening the device,
scheduling delays, or a stalled driver/device can delay cancellation or
completion indefinitely. Callers must not block the terminal waiting for a
worker. The synchronous API does not provide cancellation.

References: [ReadFile](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-readfile),
[CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex),
[GetOverlappedResult](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getoverlappedresult),
[OVERLAPPED](https://learn.microsoft.com/en-us/windows/win32/api/minwinbase/ns-minwinbase-overlapped).
