use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, SetFilePointerEx, FILE_BEGIN, FILE_FLAG_RANDOM_ACCESS,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX};
use windows_sys::Win32::System::IO::DeviceIoControl;

const GENERIC_READ_ACCESS: u32 = 0x8000_0000;

/// Safe sector-aligned reader supporting both Win32 raw volumes (`\\.\C:`) and image files.
pub struct RawVolume {
    inner: VolumeInner,
    sector_size: usize,
    total_size: u64,
    pub path: String,
    pub is_image: bool,
}

enum VolumeInner {
    WinHandle(HANDLE),
    File(File),
}

// Raw Win32 read-only handles are safe to send between threads when externally synchronized.
unsafe impl Send for RawVolume {}

impl RawVolume {
    pub fn open(path: &str, is_image: bool) -> Result<Self, String> {
        if is_image || !path.starts_with(r"\\.\") {
            let file = File::open(Path::new(path))
                .map_err(|e| format!("Failed to open image '{path}': {e}"))?;
            let size = file.metadata().map(|m| m.len()).unwrap_or(0);
            return Ok(Self {
                inner: VolumeInner::File(file),
                sector_size: 512,
                total_size: size,
                path: path.to_string(),
                is_image: true,
            });
        }

        let wide: Vec<u16> = std::ffi::OsStr::new(path)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ_ACCESS,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_RANDOM_ACCESS,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            return if err == 5 {
                Err("Access denied (requires Administrator privileges for raw NVMe/MFT access)".to_string())
            } else {
                Err(format!("Failed to open raw volume '{path}' (Win32 error {err})"))
            };
        }

        let mut sector_size = 512usize;
        let mut total_size = 0u64;
        unsafe {
            let mut geom_buf = [0u8; 256];
            let mut returned = 0u32;
            if DeviceIoControl(
                handle,
                IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
                ptr::null(),
                0,
                geom_buf.as_mut_ptr() as *mut _,
                geom_buf.len() as u32,
                &mut returned,
                ptr::null_mut(),
            ) != 0
                && returned as usize >= std::mem::size_of::<DISK_GEOMETRY_EX>()
            {
                let geom = &*(geom_buf.as_ptr() as *const DISK_GEOMETRY_EX);
                let bps = geom.Geometry.BytesPerSector as usize;
                if bps >= 512 && bps <= 65536 && bps.is_power_of_two() {
                    sector_size = bps;
                }
                if geom.DiskSize > 0 {
                    total_size = geom.DiskSize as u64;
                }
            }
        }

        Ok(Self {
            inner: VolumeInner::WinHandle(handle),
            sector_size,
            total_size,
            path: path.to_string(),
            is_image: false,
        })
    }

    pub fn size(&self) -> u64 {
        self.total_size
    }

    pub fn sector_size(&self) -> usize {
        self.sector_size
    }

    /// Reads exact `buf.len()` bytes starting at arbitrary byte `offset`.
    /// Handles sector alignment transparently for raw Win32 volume handles.
    pub fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, String> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.total_size > 0 && offset >= self.total_size {
            return Ok(0);
        }
        let max_len = if self.total_size > 0 {
            (self.total_size - offset).min(buf.len() as u64) as usize
        } else {
            buf.len()
        };

        match &mut self.inner {
            VolumeInner::File(file) => {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("Seek failed at {offset}: {e}"))?;
                let mut total = 0usize;
                while total < max_len {
                    match file.read(&mut buf[total..max_len]) {
                        Ok(0) => break,
                        Ok(n) => total += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(format!("Read failed at {}: {e}", offset + total as u64)),
                    }
                }
                Ok(total)
            }
            VolumeInner::WinHandle(handle) => {
                let sec = self.sector_size as u64;
                let aligned_start = (offset / sec) * sec;
                let head_skip = (offset - aligned_start) as usize;
                let raw_end = aligned_start + ((head_skip + max_len) as u64).div_ceil(sec) * sec;
                let read_len = (raw_end - aligned_start) as usize;

                if head_skip == 0 && max_len == read_len {
                    return raw_win32_read(*handle, aligned_start, &mut buf[..max_len]);
                }

                // Cap single bounce read to 16 MB for bounded memory usage
                let mut bounce = vec![0u8; read_len.min(16 * 1024 * 1024)];
                let got = raw_win32_read(*handle, aligned_start, &mut bounce)?;
                if got <= head_skip {
                    return Ok(0);
                }
                let copy_n = (got - head_skip).min(max_len);
                buf[..copy_n].copy_from_slice(&bounce[head_skip..head_skip + copy_n]);
                Ok(copy_n)
            }
        }
    }

    pub fn read_vec(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; len];
        let got = self.read_at(offset, &mut buf)?;
        buf.truncate(got);
        Ok(buf)
    }
}

fn raw_win32_read(handle: HANDLE, aligned_offset: u64, buf: &mut [u8]) -> Result<usize, String> {
    unsafe {
        let mut new_pos = 0i64;
        if SetFilePointerEx(handle, aligned_offset as i64, &mut new_pos, FILE_BEGIN) == 0 {
            return Err(format!(
                "SetFilePointerEx failed at {aligned_offset} (Win32 error {})",
                GetLastError()
            ));
        }
        let mut read_bytes = 0u32;
        if ReadFile(
            handle,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut read_bytes,
            ptr::null_mut(),
        ) == 0
        {
            let err = GetLastError();
            if err == 38 {
                return Ok(0); // ERROR_HANDLE_EOF
            }
            return Err(format!("ReadFile failed at {aligned_offset} (Win32 error {err})"));
        }
        Ok(read_bytes as usize)
    }
}

impl Drop for RawVolume {
    fn drop(&mut self) {
        if let VolumeInner::WinHandle(handle) = self.inner {
            unsafe {
                if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
                    CloseHandle(handle);
                }
            }
        }
    }
}

/// Ultra-fast 128-bit chunked check for NVMe TRIM DZAT zeroed pages.
#[inline]
pub fn is_all_zero_fast(data: &[u8]) -> bool {
    let (prefix, middle, suffix) = unsafe { data.align_to::<u128>() };
    if prefix.iter().any(|&b| b != 0) {
        return false;
    }
    if middle.iter().any(|&w| w != 0) {
        return false;
    }
    suffix.iter().all(|&b| b == 0)
}

/// Compute Shannon entropy (0.0 = uniform/zeroed, 8.0 = compressed/encrypted/random).
pub fn shannon_entropy(data: &[u8]) -> f32 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let len = data.len() as f32;
    let mut ent = 0.0f32;
    for &c in &counts {
        if c > 0 {
            let p = c as f32 / len;
            ent -= p * p.log2();
        }
    }
    ent
}

/// Compute percentage (0.0..=100.0) of 512-byte sectors in `data` that are all zero.
pub fn zero_sector_pct(data: &[u8]) -> f32 {
    if data.is_empty() {
        return 100.0;
    }
    let chunks = data.chunks(512);
    let mut total = 0usize;
    let mut zeros = 0usize;
    for ch in chunks {
        total += 1;
        if is_all_zero_fast(ch) {
            zeros += 1;
        }
    }
    if total == 0 {
        100.0
    } else {
        (zeros as f32 * 100.0) / total as f32
    }
}
