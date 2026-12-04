use rustsize_ntfs::{BlockSource, Geometry};
use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, GENERIC_READ, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        CreateFileW, ReadFile, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::{
        Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER},
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
    },
};

#[derive(Debug)]
pub enum VolumeError {
    AccessDenied(io::Error),
    Io(io::Error),
    InvalidGeometry,
    Cancelled,
}
impl fmt::Display for VolumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessDenied(e) => write!(
                f,
                "raw volume access denied ({e}); restart elevated or choose traversal"
            ),
            Self::Io(e) => e.fmt(f),
            Self::InvalidGeometry => write!(f, "invalid NTFS volume geometry"),
            Self::Cancelled => write!(f, "volume read cancelled"),
        }
    }
}
impl std::error::Error for VolumeError {}
impl From<io::Error> for VolumeError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::PermissionDenied {
            Self::AccessDenied(e)
        } else {
            Self::Io(e)
        }
    }
}

/// A read-only volume; the existing BlockSource interface remains synchronous.
pub struct Volume {
    file: File,
    path: Vec<u16>,
    geometry: Geometry,
    volume_bytes: u64,
    overlapped_file: Option<File>,
    event: Option<Event>,
    storage: Vec<u8>,
}
impl Volume {
    /// Open a drive letter without locking, dismounting, writing, or elevating.
    pub fn open_drive(letter: char) -> Result<Self, VolumeError> {
        if !letter.is_ascii_alphabetic() {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "expected drive letter").into(),
            );
        }
        let path: Vec<u16> = format!(r"\\.\{}:", letter.to_ascii_uppercase())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: path is a NUL-terminated UTF-16 string, security/template are null;
        // the requested handle has only GENERIC_READ, with non-exclusive sharing.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_NO_BUFFERING,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: CreateFileW returned a new valid owned handle, transferred exactly once to File.
        let file = unsafe { File::from_raw_handle(handle) };
        let mut data = NTFS_VOLUME_DATA_BUFFER::default();
        let mut returned = 0u32;
        // SAFETY: file owns a valid handle; output points to a writable structure of the specified
        // size, returned points to writable u32, and no input or overlapped operation is supplied.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_GET_NTFS_VOLUME_DATA,
                std::ptr::null(),
                0,
                (&mut data as *mut NTFS_VOLUME_DATA_BUFFER).cast(),
                std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if (returned as usize) < std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() {
            return Err(VolumeError::InvalidGeometry);
        }
        let geometry = Geometry {
            bytes_per_sector: data.BytesPerSector,
            bytes_per_cluster: data.BytesPerCluster,
            bytes_per_record: data.BytesPerFileRecordSegment,
            total_clusters: u64::try_from(data.TotalClusters)
                .map_err(|_| VolumeError::InvalidGeometry)?,
            mft_start_lcn: u64::try_from(data.MftStartLcn)
                .map_err(|_| VolumeError::InvalidGeometry)?,
            mft_valid_data_length: u64::try_from(data.MftValidDataLength)
                .map_err(|_| VolumeError::InvalidGeometry)?,
        };
        geometry
            .validate()
            .map_err(|_| VolumeError::InvalidGeometry)?;
        let volume_bytes = u64::try_from(data.NumberSectors)
            .ok()
            .and_then(|n| n.checked_mul(u64::from(data.BytesPerSector)))
            .ok_or(VolumeError::InvalidGeometry)?;
        if geometry
            .total_clusters
            .checked_mul(u64::from(geometry.bytes_per_cluster))
            .ok_or(VolumeError::InvalidGeometry)?
            > volume_bytes
        {
            return Err(VolumeError::InvalidGeometry);
        }
        Ok(Self {
            file,
            path,
            geometry,
            volume_bytes,
            overlapped_file: None,
            event: None,
            storage: Vec::new(),
        })
    }
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Read at an arbitrary offset, observing `cancel` while an I/O request is pending.
    /// Cancellation requests are checked at most 25 ms apart, but a driver may delay completion.
    pub fn read_exact_at_cancellable(
        &mut self,
        offset: u64,
        buffer: &mut [u8],
        cancel: &AtomicBool,
    ) -> Result<(), VolumeError> {
        if cancel.load(Ordering::Acquire) {
            return Err(VolumeError::Cancelled);
        }
        // A separate overlapped handle preserves the synchronous handle and its existing API.
        // SAFETY: path is terminated and the other arguments describe a read-only shared open.
        if self.overlapped_file.is_none() {
            let handle = unsafe {
                CreateFileW(
                    self.path.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error().into());
            }
            // SAFETY: ownership of the newly opened handle is transferred to File.
            self.overlapped_file = Some(unsafe { File::from_raw_handle(handle) });
        }
        if self.event.is_none() {
            // SAFETY: null security/name and a manual-reset, initially unsignalled event.
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            self.event = Some(Event(event));
        }
        let file = self.overlapped_file.as_ref().unwrap();
        let event = self.event.as_ref().unwrap();
        let result = Self::read_aligned(
            self.geometry,
            self.volume_bytes,
            &mut self.storage,
            offset,
            buffer,
            |start, aligned| overlapped_read(file, event, start, aligned, cancel),
        );
        match result {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(VolumeError::Cancelled),
            other => other.map_err(Into::into),
        }
    }

    fn read_aligned(
        geometry: Geometry,
        volume_bytes: u64,
        storage: &mut Vec<u8>,
        offset: u64,
        buffer: &mut [u8],
        read_at: impl FnOnce(u64, &mut [u8]) -> io::Result<usize>,
    ) -> io::Result<()> {
        if buffer.is_empty() {
            return if offset <= volume_bytes {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "outside volume",
                ))
            };
        }
        let sector = u64::from(geometry.bytes_per_sector);
        let end = offset
            .checked_add(buffer.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "offset overflow"))?;
        if end > volume_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "outside volume",
            ));
        }
        let start = offset / sector * sector;
        let aligned_end = end
            .checked_add(sector - 1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "offset overflow"))?
            / sector
            * sector;
        if aligned_end > volume_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "aligned read outside volume",
            ));
        }
        let len = usize::try_from(aligned_end - start)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "read too large"))?;
        // Over-allocate and select a 64 KiB-aligned subslice, without constructing raw pointers.
        let alignment = 65536usize.max(geometry.bytes_per_sector as usize);
        let size = len
            .checked_add(alignment - 1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "read too large"))?;
        if storage.len() < size {
            storage.resize(size, 0);
        }
        let shift = storage.as_ptr().align_offset(alignment);
        let aligned = &mut storage[shift..shift + len];
        let read = read_at(start, aligned)?;
        if read != len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short raw volume read",
            ));
        }
        let begin = usize::try_from(offset - start)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "offset overflow"))?;
        buffer.copy_from_slice(&aligned[begin..begin + buffer.len()]);
        Ok(())
    }
}

impl BlockSource for Volume {
    fn read_exact_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        // Clone duplicates the handle while retaining the existing synchronous semantics.
        let mut file = self.file.try_clone()?;
        Self::read_aligned(
            self.geometry,
            self.volume_bytes,
            &mut self.storage,
            offset,
            buffer,
            |start, aligned| {
                file.seek(SeekFrom::Start(start))?;
                file.read(aligned)
            },
        )
    }
}

struct Event(windows_sys::Win32::Foundation::HANDLE);
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: Event owns this valid handle and closes it exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

fn overlapped_read(
    file: &File,
    event: &Event,
    offset: u64,
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<usize> {
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let length = u32::try_from(buffer.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "read too large"))?;
    // SAFETY: every prior operation was reaped before its buffer and event can be reused.
    if unsafe { ResetEvent(event.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut overlapped = OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    };
    overlapped.Anonymous.Anonymous.Offset = offset as u32;
    overlapped.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
    let mut bytes = 0u32;
    // SAFETY: buffer, event and OVERLAPPED stay alive and unmoved until completion is reaped.
    let ok = unsafe {
        ReadFile(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            length,
            std::ptr::null_mut(),
            &mut overlapped,
        )
    };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
        let mut wait_error = None;
        let cancelled = wait_pending(cancel, || {
            // SAFETY: event is valid throughout the wait.
            match unsafe { WaitForSingleObject(event.0, 25) } {
                WAIT_OBJECT_0 => true,
                WAIT_TIMEOUT => false,
                _ => {
                    wait_error = Some(io::Error::last_os_error());
                    true
                }
            }
        });
        if cancelled || wait_error.is_some() {
            // SAFETY: operation belongs to this handle and OVERLAPPED is still live.
            // ERROR_NOT_FOUND is a completion race; reaping below is still mandatory.
            unsafe { CancelIoEx(file.as_raw_handle(), &overlapped) };
        }
        // SAFETY: waits for final completion before any operation memory can be released.
        let completed =
            unsafe { GetOverlappedResult(file.as_raw_handle(), &overlapped, &mut bytes, 1) };
        if let Some(error) = wait_error {
            return Err(error);
        }
        if cancelled {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if completed == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, error));
            }
            return Err(error);
        }
    } else {
        // SAFETY: synchronous completion has occurred; retrieve its byte count.
        if unsafe { GetOverlappedResult(file.as_raw_handle(), &overlapped, &mut bytes, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(bytes as usize)
}

fn wait_pending(cancel: &AtomicBool, mut wait: impl FnMut() -> bool) -> bool {
    loop {
        if cancel.load(Ordering::Acquire) {
            return true;
        }
        if wait() {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_before_submission() {
        let file = File::open(std::env::current_exe().unwrap()).unwrap();
        let mut buffer = [0; 1];
        // SAFETY: create a private test event.
        let event = Event(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) });
        let error =
            overlapped_read(&file, &event, 0, &mut buffer, &AtomicBool::new(true)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn pending_read_observes_cancellation() {
        let cancel = AtomicBool::new(false);
        let mut waits = 0;
        let cancelled = wait_pending(&cancel, || {
            waits += 1;
            cancel.store(true, Ordering::Release);
            false
        });
        assert!(cancelled);
        assert_eq!(waits, 1);
    }

    #[test]
    fn public_api_signatures_compile() {
        let _: fn(&mut Volume, u64, &mut [u8], &AtomicBool) -> Result<(), VolumeError> =
            Volume::read_exact_at_cancellable;
        let _: fn(&mut Volume, u64, &mut [u8]) -> io::Result<()> =
            <Volume as BlockSource>::read_exact_at;
    }
}
