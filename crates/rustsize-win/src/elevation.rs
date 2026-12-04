//! Administrator elevation through the native Windows shell (UAC).
//!
//! The relaunch uses `ShellExecuteExW` with the `runas` verb directly; no
//! PowerShell, CMD, scripts or helper executables are involved.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE},
    Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

/// Returns true when the process token is elevated (running as Administrator).
pub fn is_elevated() -> io::Result<bool> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo-handle from GetCurrentProcess needs no closing; token is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: token is open; the output buffer matches the requested class and length.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: token was returned by OpenProcessToken and is closed exactly once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        Err(error)
    } else {
        Ok(elevation.TokenIsElevated != 0)
    }
}

/// Returns true when `error` means the user dismissed the UAC prompt.
pub fn is_cancelled(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_CANCELLED as i32)
}

/// Starts the current executable elevated with `arguments`, in the current
/// working directory. The caller should exit once this returns `Ok`.
pub fn relaunch_elevated(arguments: &[OsString]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let directory = std::env::current_dir()?;
    let parameters: Vec<u16> = command_line(arguments).into_iter().chain(Some(0)).collect();
    let file = wide(exe.as_os_str());
    let verb = wide(OsStr::new("runas"));
    let directory = wide(directory.as_os_str());

    // SAFETY: SHELLEXECUTEINFOW is plain old data; zero is a valid initial state.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.lpDirectory = directory.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    // SAFETY: every string is NUL-terminated and outlives the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !info.hProcess.is_null() {
        // SAFETY: ShellExecuteExW returned an owned process handle.
        unsafe { CloseHandle(info.hProcess) };
    }
    Ok(())
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

/// Builds a command line that `CommandLineToArgvW` splits back into exactly
/// `arguments`. The executable name is not included.
fn command_line(arguments: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();
    for (index, argument) in arguments.iter().enumerate() {
        if index > 0 {
            line.push(u16::from(b' '));
        }
        line.extend(quote_argument(argument));
    }
    line
}

/// Quotes one argument using the Microsoft C runtime rules. Backslashes are
/// literal unless they precede a double quote or end a quoted argument, so
/// drive roots (`C:\`) and paths with trailing backslashes survive intact.
fn quote_argument(argument: &OsStr) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let units: Vec<u16> = argument.encode_wide().collect();
    let quoted = units.is_empty()
        || units
            .iter()
            .any(|&unit| unit == u16::from(b' ') || unit == u16::from(b'\t') || unit == QUOTE);
    let mut out = Vec::with_capacity(units.len() + 2);
    if quoted {
        out.push(QUOTE);
    }
    let mut backslashes = 0usize;
    for &unit in &units {
        match unit {
            BACKSLASH => {
                backslashes += 1;
                out.push(BACKSLASH);
            }
            QUOTE => {
                // Double the pending backslashes, then escape the quote.
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
                out.push(BACKSLASH);
                out.push(QUOTE);
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(unit);
            }
        }
    }
    if quoted {
        // Trailing backslashes must be doubled so they do not escape the closing quote.
        out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
        out.push(QUOTE);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};

    fn quoted(text: &str) -> String {
        String::from_utf16(&quote_argument(OsStr::new(text))).unwrap()
    }

    /// Splits a command line with the Windows parser, skipping the program name.
    fn split(arguments: &[&str]) -> Vec<OsString> {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        let mut line: Vec<u16> = "rustsize.exe ".encode_utf16().collect();
        line.extend(command_line(&arguments));
        line.push(0);
        let mut count = 0;
        // SAFETY: line is NUL-terminated; the returned array has `count` entries.
        let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut count) };
        assert!(!argv.is_null());
        let mut result = Vec::new();
        for index in 1..count as usize {
            // SAFETY: argv holds `count` pointers to NUL-terminated strings.
            let text = unsafe { *argv.add(index) };
            let mut len = 0;
            // SAFETY: each string is NUL-terminated.
            while unsafe { *text.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: len code units precede the terminator.
            let units = unsafe { std::slice::from_raw_parts(text, len) };
            result.push(OsString::from_wide(units));
        }
        // SAFETY: the array was allocated by CommandLineToArgvW with LocalAlloc.
        unsafe { LocalFree(argv.cast()) };
        result
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(quoted(r"C:\"), r"C:\");
        assert_eq!(quoted(r"C:\Program Files"), r#""C:\Program Files""#);
        assert_eq!(quoted(r"C:\dir\"), r"C:\dir\");
        assert_eq!(quoted(r"C:\my dir\"), r#""C:\my dir\\""#);
        assert_eq!(quoted(""), r#""""#);
        assert_eq!(quoted(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn elevation_query_succeeds() {
        is_elevated().expect("token elevation query");
    }

    #[test]
    fn command_line_round_trips_through_windows_parser() {
        let cases = [
            r"C:\",
            r"D:\",
            r"C:\Program Files",
            r"C:\Users\José Ü\日本語\😀",
            r"C:\trailing\",
            r"C:\two trailing\\",
            r"\\server\share\",
            "tab\there",
            r#"quote"inside"#,
            r#"back\slash\"quote"#,
            "",
            "--elevation-relaunch",
            "--engine",
            "mft",
        ];
        for case in cases {
            assert_eq!(split(&[case]), vec![OsString::from(case)], "case {case:?}");
        }
        let all = [r"C:\", r"C:\Program Files", "--metric", "logical"];
        let expected: Vec<OsString> = all.iter().map(OsString::from).collect();
        assert_eq!(split(&all), expected);
    }
}
