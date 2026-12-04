use std::{io, path::Path};

pub trait FileActions {
    fn reveal(&self, path: &Path) -> io::Result<()>;
    fn open(&self, path: &Path) -> io::Result<()>;
    fn copy_path(&self, path: &Path) -> io::Result<()>;
}

#[derive(Default, Clone, Copy)]
pub struct SystemShell;

#[cfg(any(windows, test))]
fn explorer_argument(path: &Path) -> String {
    format!("/select,\"{}\"", path.display())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GlobalFree, RPC_E_CHANGED_MODE},
        System::{
            Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::{
            Shell::{
                ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteExW,
                SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };

    fn validate(path: &Path) -> io::Result<()> {
        std::fs::metadata(path).map(|_| ()).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Path not found; it may have changed or exceed MAX_PATH. Rescan with R",
                )
            } else {
                error
            }
        })
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn fallback(path: &Path) -> io::Result<()> {
        std::process::Command::new("explorer.exe")
            .arg(explorer_argument(path))
            .spawn()
            .map(|_| ())
    }

    impl FileActions for SystemShell {
        fn reveal(&self, path: &Path) -> io::Result<()> {
            validate(path)?;
            // SAFETY: null reserved pointer and a valid apartment flag.
            let initialized =
                unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            if initialized < 0 && initialized != RPC_E_CHANGED_MODE {
                return fallback(path);
            }
            let path_wide = wide(path);
            // SAFETY: the path is NUL-terminated and remains alive during the call.
            let pidl = unsafe { ILCreateFromPathW(path_wide.as_ptr()) };
            let selected = if pidl.is_null() {
                false
            } else {
                // SAFETY: pidl is a valid shell-allocated PIDL; no child array is supplied.
                let result = unsafe { SHOpenFolderAndSelectItems(pidl, 0, ptr::null(), 0) };
                // SAFETY: pidl was returned by ILCreateFromPathW and is freed exactly once.
                unsafe { ILFree(pidl) };
                result >= 0
            };
            if initialized >= 0 {
                // SAFETY: balances the successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
            if selected {
                Ok(())
            } else {
                fallback(path)
            }
        }

        fn open(&self, path: &Path) -> io::Result<()> {
            validate(path)?;
            let path = wide(path);
            let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
            let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE;
            info.lpVerb = verb.as_ptr();
            info.lpFile = path.as_ptr();
            info.nShow = SW_SHOWNORMAL;
            // SAFETY: info is initialized and the terminated strings outlive the call.
            if unsafe { ShellExecuteExW(&mut info) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if !info.hProcess.is_null() {
                // SAFETY: ShellExecuteExW returned an owned process handle.
                unsafe { CloseHandle(info.hProcess) };
            }
            Ok(())
        }

        fn copy_path(&self, path: &Path) -> io::Result<()> {
            validate(path)?;
            let text = wide(path);
            // SAFETY: a null owner opens the clipboard for the current task.
            if unsafe { OpenClipboard(ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let result = (|| {
                // SAFETY: the clipboard is open on this thread.
                if unsafe { EmptyClipboard() } == 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: allocation size covers the entire terminated UTF-16 buffer.
                let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) };
                if memory.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: memory is a newly allocated movable global block.
                let target = unsafe { GlobalLock(memory) }.cast::<u16>();
                if target.is_null() {
                    let error = io::Error::last_os_error();
                    // SAFETY: ownership has not been transferred.
                    unsafe { GlobalFree(memory) };
                    return Err(error);
                }
                // SAFETY: target has room for text.len() UTF-16 units and does not overlap text.
                unsafe { ptr::copy_nonoverlapping(text.as_ptr(), target, text.len()) };
                // SAFETY: balances the successful GlobalLock.
                unsafe { GlobalUnlock(memory) };
                // SAFETY: the clipboard is open and memory is unlocked, movable global memory.
                if unsafe { SetClipboardData(13, memory) }.is_null() {
                    let error = io::Error::last_os_error();
                    // SAFETY: clipboard ownership was not transferred on failure.
                    unsafe { GlobalFree(memory) };
                    return Err(error);
                }
                Ok(())
            })();
            // SAFETY: balances the successful OpenClipboard.
            let closed = unsafe { CloseClipboard() };
            result?;
            if closed == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(not(windows))]
impl FileActions for SystemShell {
    fn reveal(&self, _: &Path) -> io::Result<()> {
        unsupported()
    }
    fn open(&self, _: &Path) -> io::Result<()> {
        unsupported()
    }
    fn copy_path(&self, _: &Path) -> io::Result<()> {
        unsupported()
    }
}

#[cfg(not(windows))]
fn unsupported() -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "shell actions require Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_argument_is_single_quoted_argument() {
        let argument = explorer_argument(Path::new(r"C:\a b\file.txt"));
        assert_eq!(argument, r#"/select,"C:\a b\file.txt""#);
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(&argument);
        assert_eq!(command.get_args().count(), 1);
        assert_eq!(command.get_args().next().unwrap(), argument.as_str());
    }

    #[cfg(windows)]
    #[test]
    fn clipboard_path_roundtrip() {
        use std::{os::windows::ffi::OsStrExt, ptr, thread, time::Duration};
        use windows_sys::Win32::System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            Memory::{GlobalLock, GlobalUnlock},
        };

        let path = std::env::current_exe().unwrap();
        SystemShell.copy_path(&path).unwrap();
        let mut opened = false;
        for _ in 0..20 {
            // SAFETY: a null owner opens the clipboard for the current task.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !opened {
            eprintln!("clipboard roundtrip skipped: clipboard remained busy");
            return;
        }
        let result = (|| {
            // SAFETY: the clipboard is open on this thread.
            let memory = unsafe { GetClipboardData(13) };
            if memory.is_null() {
                return Err("CF_UNICODETEXT unavailable");
            }
            // SAFETY: CF_UNICODETEXT is stored in a global memory object.
            let text = unsafe { GlobalLock(memory) }.cast::<u16>();
            if text.is_null() {
                return Err("GlobalLock failed");
            }
            let mut len = 0;
            // SAFETY: clipboard Unicode text is NUL-terminated.
            unsafe {
                while *text.add(len) != 0 {
                    len += 1;
                }
            }
            // SAFETY: the buffer contains len UTF-16 units before its terminator.
            let actual = unsafe { std::slice::from_raw_parts(text, len) }.to_vec();
            // SAFETY: balances the successful GlobalLock.
            unsafe { GlobalUnlock(memory) };
            Ok(actual)
        })();
        // SAFETY: balances the successful OpenClipboard, even on read failure.
        let closed = unsafe { CloseClipboard() };
        assert_ne!(closed, 0, "CloseClipboard failed");
        assert_eq!(
            result.unwrap(),
            path.as_os_str().encode_wide().collect::<Vec<_>>()
        );
    }

    #[cfg(windows)]
    #[test]
    fn missing_path_returns_not_found() {
        let missing = std::env::temp_dir()
            .join(format!("rustsize-missing-{}", std::process::id()))
            .join("missing");
        for result in [
            SystemShell.reveal(&missing),
            SystemShell.open(&missing),
            SystemShell.copy_path(&missing),
        ] {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        }
    }

    #[test]
    fn trait_object() {
        let _: &dyn FileActions = &SystemShell;
    }
}
