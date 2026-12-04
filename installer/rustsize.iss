; RustSize Windows installer (Inno Setup 6).
;
; Build (from the repository root, after `cargo build --workspace --release`):
;   ISCC.exe /DAppVersion=<version> installer\rustsize.iss
;
; The version must come from the Cargo workspace (`[workspace.package] version`).
; See README.md, "Building the installer", for the command that reads it.

#ifndef AppVersion
  #error AppVersion is required. Pass /DAppVersion=<version> read from Cargo.toml.
#endif
#ifndef TargetArch
  #define TargetArch "x64"
#endif
#ifndef ReleaseDir
  #define ReleaseDir "..\target\release"
#endif

#define AppName "RustSize"
#define AppExe "rustsize.exe"

; The AppId identifies the product across releases. Never change it: it is how
; Setup recognises an upgrade and avoids duplicate Installed Apps entries.
[Setup]
AppId={{1619EF1A-275B-40DE-BC12-81A348426BC4}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=RustSize contributors
AppComments=Disk-space analyzer for NTFS volumes
VersionInfoVersion={#AppVersion}
VersionInfoProductVersion={#AppVersion}
VersionInfoDescription=RustSize installer
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesEnvironment=yes
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\rustsize.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName} {#AppVersion}
OutputDir=..\dist
OutputBaseFilename=rustsize-{#AppVersion}-windows-{#TargetArch}-setup

[Tasks]
Name: "addtopath"; Description: "Add the installation folder to the system &PATH"
Name: "explorermenu"; Description: "Add &Windows Explorer context menu entries (folders, drives and folder backgrounds)"

[Files]
Source: "{#ReleaseDir}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

; Explorer verbs for three shell targets: Directory (a folder item), Drive (a
; drive root) and Directory\Background (the empty area of an open folder).
;
; Quoting: `%1` and `%V` are quoted, so paths with spaces survive. A drive root
; (`C:\`) must not be quoted: a quoted trailing backslash is read back with a
; stray quote, so the Drive verbs pass `%1` bare (drive roots contain no spaces).
; The Background verbs quote `%V`; a trailing quote from a path ending in `\` is
; repaired by RustSize at startup (`repair_shell_argument`).
;
; Admin verbs carry HasLUAShield, which displays the UAC shield, and pass
; `--elevated` so RustSize relaunches itself through UAC when needed.
;
; When the context menu task is not selected, the `deletekey` entries remove any
; verbs left by an earlier version, so unchecking it on upgrade takes effect.
[Registry]
; Directory: Open with RustSize
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSize"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSize"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSize\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSize"; Flags: deletekey; Tasks: not explorermenu
; Directory: Open with RustSize (Administrator)
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSizeAdmin"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize (Administrator)"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSizeAdmin"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSizeAdmin"; ValueType: string; ValueName: "HasLUAShield"; ValueData: ""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSizeAdmin\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" --elevated ""%1"""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\shell\RustSizeAdmin"; Flags: deletekey; Tasks: not explorermenu
; Drive: Open with RustSize
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSize"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSize"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSize\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" %1"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSize"; Flags: deletekey; Tasks: not explorermenu
; Drive: Open with RustSize (Administrator)
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSizeAdmin"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize (Administrator)"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSizeAdmin"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSizeAdmin"; ValueType: string; ValueName: "HasLUAShield"; ValueData: ""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSizeAdmin\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" --elevated %1"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Drive\shell\RustSizeAdmin"; Flags: deletekey; Tasks: not explorermenu
; Folder background: Open with RustSize
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSize"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSize"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSize\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%V"""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSize"; Flags: deletekey; Tasks: not explorermenu
; Folder background: Open with RustSize (Administrator)
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSizeAdmin"; ValueType: string; ValueName: ""; ValueData: "Open with RustSize (Administrator)"; Flags: uninsdeletekey; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSizeAdmin"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#AppExe}"",0"; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSizeAdmin"; ValueType: string; ValueName: "HasLUAShield"; ValueData: ""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSizeAdmin\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" --elevated ""%V"""; Tasks: explorermenu
Root: HKLM; Subkey: "Software\Classes\Directory\Background\shell\RustSizeAdmin"; Flags: deletekey; Tasks: not explorermenu

[Code]
// PATH is the one part of the installer that needs Pascal: Inno has no
// declarative way to append to or remove one entry of a list value.
//
// Ownership: an entry is removed on uninstall only if this installer added it.
// That is recorded in OwnerKey/OwnerValue. A PATH entry that the user added
// themselves is never touched.

const
  PathKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  OwnerKey = 'Software\RustSize';
  OwnerValue = 'PathEntryAdded';

// Returns PathList without the entries that name Dir (case-insensitive, trailing
// backslash ignored). All other entries, including empty ones, are kept as-is.
function WithoutDirectory(const PathList, Dir: string; var Removed: Boolean): string;
var
  Rest, Entry: string;
  Sep: Integer;
  First: Boolean;
begin
  Result := '';
  Removed := False;
  First := True;
  Rest := PathList + ';';
  while Rest <> '' do
  begin
    Sep := Pos(';', Rest);
    Entry := Copy(Rest, 1, Sep - 1);
    Rest := Copy(Rest, Sep + 1, Length(Rest));
    if (Entry <> '') and (CompareText(RemoveBackslash(Entry), RemoveBackslash(Dir)) = 0) then
      Removed := True
    else
    begin
      if not First then
        Result := Result + ';';
      Result := Result + Entry;
      First := False;
    end;
  end;
end;

procedure AddDirectoryToPath;
var
  PathList, NewPath, Dir: string;
  Removed: Boolean;
begin
  Dir := ExpandConstant('{app}');
  if not RegQueryStringValue(HKLM, PathKey, 'Path', PathList) then
    PathList := '';
  // Already present (for example after an upgrade): leave the value and ownership alone.
  WithoutDirectory(PathList, Dir, Removed);
  if Removed then
    Exit;
  if PathList = '' then
    NewPath := Dir
  else if PathList[Length(PathList)] = ';' then
    NewPath := PathList + Dir
  else
    NewPath := PathList + ';' + Dir;
  if RegWriteExpandStringValue(HKLM, PathKey, 'Path', NewPath) then
    RegWriteDWordValue(HKLM, OwnerKey, OwnerValue, 1);
end;

procedure RemoveOwnedDirectoryFromPath;
var
  PathList, NewPath: string;
  Removed: Boolean;
  Owned: Cardinal;
begin
  if not RegQueryDWordValue(HKLM, OwnerKey, OwnerValue, Owned) or (Owned <> 1) then
    Exit;
  if RegQueryStringValue(HKLM, PathKey, 'Path', PathList) then
  begin
    NewPath := WithoutDirectory(PathList, ExpandConstant('{app}'), Removed);
    if Removed then
      RegWriteExpandStringValue(HKLM, PathKey, 'Path', NewPath);
  end;
  RegDeleteValue(HKLM, OwnerKey, OwnerValue);
  RegDeleteKeyIfEmpty(HKLM, OwnerKey);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddDirectoryToPath
    else
      RemoveOwnedDirectoryFromPath;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveOwnedDirectoryFromPath;
end;
