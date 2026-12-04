# RustSize

**A fast, read-only disk-space analyzer for Windows that reads the NTFS Master File Table directly, so you can see where your space goes in seconds instead of minutes.**

RustSize is a terminal (TUI) application written in Rust. It is inspired by
TreeSize, but instead of recursively walking millions of files through the
normal filesystem API, it reads the MFT that NTFS already maintains for every
file on a volume.

> **Status: early development.** The MFT engine and the traversal fallback work,
> but the project is pre-1.0 and not yet validated on all hardware. See
> [Status](#status) before relying on it for anything important.

## Why RustSize?

Most disk analyzers answer the question "what is using my space?" by opening
every directory and every file. On a system with hundreds of thousands or
millions of files, that is slow, and it is often the filesystem API overhead
rather than the disk that takes the time.

NTFS already keeps a catalogue of every file record on the volume in the MFT.
RustSize reads that catalogue directly, in large sequential blocks, and builds
a hierarchical size index from it. The result is a full-volume view that can be
explored while it is still filling in.

## What makes it stand out

- **Direct MFT scanning.** Reads NTFS metadata straight from the volume instead
  of querying files one by one.
- **Live results.** The index updates while the scan runs. You can navigate
  immediately instead of waiting for a final total.
- **Explainable numbers.** Accounting follows documented rules: each file record
  is counted once, hardlinks and DOS aliases are handled deliberately, and
  alternate data streams are counted as distinct streams. See
  [ADR 0004](docs/adr/0004-accounting.md).
- **Honest about gaps.** When the allocation of a file cannot be determined
  reliably (for example some compressed, deduplicated or cloud-backed files),
  RustSize marks it as unknown instead of guessing from its logical size.
- **Logical and allocated sizes.** Switch between the apparent size of a file and
  the space it actually occupies on disk (cluster-aligned, sparse holes
  excluded).
- **Safe by design.** The scanner is strictly read-only. Navigation never
  executes anything, and file actions re-check the path before acting, because
  the index is a live view of a changing disk.
- **Falls back gracefully.** If raw volume access is denied, RustSize can scan
  with normal filesystem traversal instead.

## Features

- Volume picker (`V`) that lists mounted volumes and their filesystems, without
  starting a scan automatically.
- Hierarchical browser: enter folders with `Enter` or `→`, go back with `←` or
  `Backspace`.
- Sorting (`S`) and switching between logical and allocated size (`M`).
- Search (`/`) and a list of the largest items (`L`).
- Per-item actions (`O`): reveal in Explorer, open, show details, or copy the
  path. `Esc` closes the menu without doing anything.
- Diagnostics view (`D`) that reports skipped or unresolved records.
- Help overlay (`?`).
- Rescan (`R`).

## Requirements

- Windows 10 or 11, x64
- Stable Rust toolchain with the MSVC target
- Visual Studio C++ build tools (for the MSVC linker)
- An **elevated (Administrator) terminal**, or `--elevated`, for raw MFT access.
  Without elevation, Windows usually denies raw volume access; see [Usage](#usage).

## Installation

Two options are published with each release:

- **Installer** (`rustsize-<version>-windows-x64-setup.exe`): installs to
  `C:\Program Files\RustSize`, registers RustSize under *Installed Apps*, and
  offers two optional tasks, both enabled by default:
  - *Add the installation folder to the system PATH*, so `rustsize` works from any terminal.
  - *Add Windows Explorer context menu entries*, see [Explorer integration](#windows-explorer-integration).
- **Portable archive** (`rustsize-<version>-windows-x64.zip`): unzip anywhere and run
  `rustsize.exe`. Nothing is registered and nothing is added to PATH.

Each download has a `.sha256` file. Check it with:

```powershell
(Get-FileHash -Algorithm SHA256 .\rustsize-<version>-windows-x64-setup.exe).Hash
```

The installer requires Administrator rights (it writes to Program Files and the
machine registry). Upgrading by running a newer installer keeps the same product
entry: it does not create duplicate *Installed Apps* entries, PATH entries or
context menu entries.

Build from source:

```powershell
git clone https://github.com/<your-account>/treesize.git
cd treesize
cargo build --release
```

The binary is written to `target\release\rustsize.exe`.

### Silent installation and uninstallation

Run from an elevated prompt. `/VERYSILENT` shows no UI, `/SUPPRESSMSGBOXES`
suppresses dialogs, and `/NORESTART` prevents a reboot prompt.

```powershell
# Install with both optional tasks (the default)
.\rustsize-0.1.0-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

# Install without the Explorer context menu
.\rustsize-0.1.0-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /MERGETASKS="!explorermenu"

# Install to another folder
.\rustsize-0.1.0-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="C:\Tools\RustSize"

# Uninstall
& "C:\Program Files\RustSize\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Uninstalling removes the program files, the Installed Apps entry, the context
menu entries, and the PATH entry, but only if the installer added it. RustSize
stores no user data or configuration, so nothing else is left behind.

### Building the installer locally

The installer is built with [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(free; for example `winget install JRSoftware.InnoSetup`). Build the release
binary first, then compile the script. The version is read from the Cargo
workspace, so it is not written anywhere else:

```powershell
cargo build --workspace --release
$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
  Where-Object name -eq 'rustsize-cli' | Select-Object -ExpandProperty version
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" "/DAppVersion=$version" installer\rustsize.iss
```

The installer is written to `dist\rustsize-<version>-windows-x64-setup.exe`.
Inno Setup also installs per-user under `%LOCALAPPDATA%\Programs\Inno Setup 6`;
use that `ISCC.exe` path if it is the one installed.

## Windows Explorer integration

When the *Explorer context menu* task is selected, two entries are added. They
appear when you right-click:

- a folder,
- a drive,
- the empty background of an open folder.

| Entry | Runs |
| --- | --- |
| **Open with RustSize** | `rustsize.exe <path>` |
| **Open with RustSize (Administrator)** | `rustsize.exe --elevated <path>`, with the UAC shield |

Both entries use the RustSize executable as their icon. The entries are written
under `HKLM\Software\Classes` (`Directory\shell`, `Drive\shell` and
`Directory\Background\shell`), and no scripts or wrapper programs are involved.

Paths are passed to RustSize with Windows quoting rules, so drive roots (`C:\`),
folders with spaces, Unicode names and paths ending in `\` all reach RustSize
unchanged.

### Administrator mode

The *(Administrator)* entry, and `rustsize --elevated`, request elevation: if
RustSize is not already elevated, it relaunches itself through the UAC prompt
with the same arguments. Raw MFT access needs elevation (see [Elevation](#elevation)).
Cancelling the UAC prompt stops the launch without a scan.

## Usage

Start the picker:

```powershell
cargo run --release
```

Scan a volume directly with the MFT engine (run from an elevated terminal):

```powershell
cargo run --release -- C:\ --engine mft --metric allocated
```

Command-line options:

| Option | Values | Default | Description |
| --- | --- | --- | --- |
| `[PATH]` | drive path, e.g. `C:\` or `C:\dev` | — | Path to scan. Opens the picker if omitted. |
| `--engine` | `auto`, `mft`, `traversal` | `auto` | Scan engine. `auto` tries MFT and falls back to traversal. |
| `--metric` | `allocated`, `logical` | `allocated` | Initial size metric. |
| `--benchmark` | flag | off | Print scan statistics as JSON and exit. Requires `PATH`. |
| `--elevated` | flag | off | Run as Administrator. Relaunches through the UAC prompt if not already elevated. Windows only. |

Run `cargo run -- --help` for the full list.

Elevate for MFT access without opening an elevated terminal:

```powershell
rustsize.exe --elevated C:\
rustsize.exe --elevated "C:\Program Files"
rustsize.exe --elevated
```

### Elevation

`--elevated` checks whether the process token is already elevated. If it is not,
RustSize relaunches its own executable with the `runas` verb (Windows
`ShellExecuteExW`) and the same arguments and working directory, then exits. The
elevated copy opens in its own window. Without `--elevated`, RustSize never
requests elevation.

- Cancelling the UAC prompt exits with an error and no scan runs. Run again
  and approve the prompt, or drop `--elevated` to continue without
  administrator rights.
- If the relaunched copy is still not elevated, RustSize reports this and stops
  rather than prompting again.
- Arguments are quoted for the Windows command line, so drive roots (`C:\`),
  paths with spaces, Unicode and trailing backslashes are passed unchanged.

### Engines

- **`mft`** reads the NTFS Master File Table of the drive. It requires a
  drive-letter path and an elevated terminal. Scans of subdirectories are
  filtered from the volume index.
- **`traversal`** walks the filesystem with normal API calls. It works without
  elevation and on any path, but is slower on large trees.
- **`auto`** uses MFT when access is available and falls back to traversal
  otherwise. RustSize does not elevate itself unless `--elevated` is given.

### Keyboard

| Key | Action |
| --- | --- |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move selection |
| `Enter` / `→` | Enter folder |
| `←` / `Backspace` | Go back |
| `Tab` | Cycle view |
| `S` | Sort |
| `M` | Toggle logical / allocated |
| `/` | Search |
| `L` | Largest items |
| `O` | Actions for selected item |
| `V` | Volume picker |
| `R` | Rescan |
| `D` | Diagnostics |
| `?` | Help |
| `Q` / `Ctrl+C` | Quit |

## How it works

1. **Bootstrap.** The volume boot sector is read to find the MFT location and
   record geometry; the MFT's own runlist is then followed to read the full
   table.
2. **Decode.** Each file record is parsed with checked, bounds-verified code
   (`rustsize-ntfs`, which forbids `unsafe`). Attributes, extension records and
   runlists are validated. All-zero record slots are unused and skipped. A record
   that fails to decode is re-read once; if it still fails, it is counted as
   rejected in the diagnostics.
3. **Account.** Records are merged into a single tree, each file counted once,
   with logical and allocated sizes aggregated up the directory chain.
4. **Present.** The index is streamed to the TUI in batches while the scan runs.

### Crates

| Crate | Responsibility |
| --- | --- |
| `rustsize-cli` | Command-line entry point and worker |
| `rustsize-core` | Tree index and aggregation |
| `rustsize-scan` | MFT and traversal scan engines |
| `rustsize-ntfs` | Platform-independent NTFS metadata parser |
| `rustsize-win` | Windows volume I/O, volume discovery, file actions |
| `rustsize-tui` | Terminal UI |

## Status

RustSize is in active development. What works today:

- MFT scanning of NTFS volumes (read-only), with live partial results
- Traversal scanning as a fallback
- Logical and allocated accounting, with unknown-allocation tracking
- Interactive browser, search, largest items, file actions and diagnostics

Known limitations:

- The NTFS parser is incomplete: attribute-list streams whose own mapping needs
  extension records are not yet supported. Results from such records are
  reported as partial, not silently wrong.
- Raw reads are not a snapshot. The index reflects a disk that is still changing.
  A record that was in use at the first read but gone or changed at the re-read
  is counted as unresolved ("changed during scan").
- Metadata records 0–15 (except the root, record 5) are excluded, and so are
  files that live only inside them, such as `$Extend` children. Files whose parent
  directory is missing from the index are reported as unresolved ("parent not
  indexed or cyclic") and make the scan partial. Parents that are themselves
  metadata descendants, such as `$Extend\$RmMetadata`, are not yet excluded
  transitively, so their children may show up there.
- Empty runlists are accepted only for attributes without clusters. Any other
  empty mapping is rejected.
- Raw handle reads are synchronous and may block on a stalled device.
- `--benchmark` does not yet support the MFT engine; it works with traversal.
- Validation has been limited so far. Please report issues with your volume type
  and layout.

See [`docs/adr/`](docs/adr) for the design decisions and parser limitations, and
[`spec.md`](spec.md) for the full product specification.

## Development

```powershell
cargo build --release
cargo test --workspace
```

Architecture decisions are recorded in [`docs/adr/`](docs/adr).

## Non-goals

RustSize is deliberately narrow. It does not:

- delete, move or modify files, or change permissions
- recover deleted files
- read the contents of user files
- send telemetry or make network requests
- keep a persistent index database

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this project by you shall be dual licensed as above, without
any additional terms or conditions.
