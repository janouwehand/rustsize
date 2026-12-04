# ADR 0005: File and folder actions

Open an explicit action popup for the selected row instead of acting on
navigation. Enter/Right on a directory still navigates; Enter/Right on a file
opens the popup; `O` opens the popup for either kind. The popup offers Reveal
in Explorer, Open (Open in Explorer for directories), Details and Copy path.
Esc closes it without acting. The popup is a state machine in `rustsize-tui`
and returns a semantic action; the CLI performs the OS call.

Derive the target path lazily from `root_path` + `breadcrumb[1..]` + the row
name. `breadcrumb[0]` is the scan's display label (it carries the
"best-effort live scan" suffix), not a path component. Storing a `PathBuf` per
row would duplicate a path for every indexed record, so it is avoided; only the
selected row is materialised. Every action revalidates the path because the
MFT index is a best-effort live view and a record may have disappeared or been
renamed since it was read. A missing path produces a short notice and a rescan
hint, never a shell error dialog.

Reveal uses `SHOpenFolderAndSelectItems` on a COM-initialised thread, falling
back to `explorer.exe` with a single `/select,"<path>"` argument. The COM API
is the documented "open the folder and select the item" operation and avoids
the quoting and comma ambiguity of the command line. Open uses
`ShellExecuteW "open"` rather than `cmd /c start`, so nothing is parsed by a
shell.

Consequences:

- The application is often elevated because raw MFT access needs it, while
  Explorer runs at medium integrity. Revealing from an elevated process can
  fail to reuse the existing Explorer window. The fallback still opens the
  containing folder and the README documents the limitation; a future
  de-elevation helper can improve selection reliability.
- Shell-associated console programs (`.bat`, `.cmd`, `.ps1`, console
  executables) inherit the console and would leave raw mode and the alternate
  screen inconsistent. Open uses `ShellExecuteExW` with `SEE_MASK_NO_CONSOLE`
  and `SEE_MASK_NOCLOSEPROCESS`, so such a program receives a separate console
  instead of the TUI's; the returned process handle is closed immediately.
- Paths beyond `MAX_PATH` cannot be revealed by Explorer as-is. The action
  reports the failure and the containing-folder fallback is used when possible;
  `\\?` prefixes are never passed to the shell.
- Navigation remains side-effect free. "No file execution on Enter" is
  preserved: opening is always an explicit popup choice.

Rejected alternatives: opening Explorer directly on Enter (accidental
execution, conflicts with the metadata-panel contract); `explorer.exe /select`
as the primary mechanism (unreliable for commas, long paths and existing
windows); a per-row full-path cache (memory cost on million-record volumes).

References: [SHOpenFolderAndSelectItems](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shopenfolderandselectitems),
[ShellExecuteW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecutew),
[CoInitializeEx](https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-coinitializeex).
