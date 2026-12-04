//! Volume discovery and read-only Windows volume I/O.

use std::{io, path::PathBuf};

pub mod shell;
pub use shell::{FileActions, SystemShell};
#[cfg(windows)]
pub mod elevation;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolumeInfo {
    pub root: PathBuf,
    pub filesystem: String,
}

#[cfg(windows)]
pub fn discover_volumes() -> io::Result<Vec<VolumeInfo>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::{GetLogicalDriveStringsW, GetVolumeInformationW};
    // SAFETY: A null buffer with length zero requests the necessary buffer size.
    let needed = unsafe { GetLogicalDriveStringsW(0, std::ptr::null_mut()) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; needed as usize + 1];
    // SAFETY: buffer is writable for the supplied length and remains alive.
    let written = unsafe { GetLogicalDriveStringsW(buffer.len() as u32, buffer.as_mut_ptr()) };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    if written as usize >= buffer.len() {
        return Err(io::Error::other("drive list changed during discovery"));
    }
    Ok(buffer[..written as usize]
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let root = PathBuf::from(OsString::from_wide(s));
            let terminated: Vec<u16> = s.iter().copied().chain(Some(0)).collect();
            let mut filesystem = [0u16; 256];
            // SAFETY: root is NUL terminated and the output buffer is writable.
            let ok = unsafe {
                GetVolumeInformationW(
                    terminated.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    filesystem.as_mut_ptr(),
                    filesystem.len() as u32,
                )
            };
            let len = filesystem
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(filesystem.len());
            VolumeInfo {
                root,
                filesystem: if ok == 0 {
                    String::new()
                } else {
                    String::from_utf16_lossy(&filesystem[..len])
                },
            }
        })
        .collect())
}

#[cfg(windows)]
mod volume;
#[cfg(windows)]
pub use volume::{Volume, VolumeError};

#[cfg(not(windows))]
pub fn discover_volumes() -> io::Result<Vec<VolumeInfo>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "volume discovery requires Windows",
    ))
}
