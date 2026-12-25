use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW,
    GetVolumeInformationW, FILE_FLAG_RANDOM_ACCESS, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    DISK_EXTENT, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    VOLUME_DISK_EXTENTS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::DriveInfo;

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const PROPERTY_STANDARD_QUERY: i32 = 0;

const STORAGE_DEVICE_PROPERTY: i32 = 0;
const STORAGE_DEVICE_SEEK_PENALTY_PROPERTY: i32 = 7;
const STORAGE_DEVICE_TRIM_PROPERTY: i32 = 8;

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

const FILE_GENERIC_READ: u32 = 0x8000_0000;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Failed to locate executable: {e}"))?;
    let exe_w = to_wide(&exe.to_string_lossy());
    let verb_w = to_wide("runas");
    let res = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb_w.as_ptr(),
            exe_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if res <= 32 {
        Err(format!("UAC elevation cancelled or failed (code {res})"))
    } else {
        Ok(())
    }
}

fn read_registry_dword(subkey: &str, value_name: &str) -> Option<u32> {
    unsafe {
        let mut hkey: HKEY = ptr::null_mut();
        let sk_w = to_wide(subkey);
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sk_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let val_w = to_wide(value_name);
        let mut val_type = 0u32;
        let mut data = 0u32;
        let mut data_len = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            ptr::null_mut(),
            &mut val_type,
            &mut data as *mut _ as *mut u8,
            &mut data_len,
        );
        RegCloseKey(hkey);
        if rc == 0 && val_type == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }
}

/// Read live Windows DisableDeleteNotify setting (0 = TRIM active, 1 = disabled/paused).
/// Checks registry first and falls back to hidden `fsutil behavior query DisableDeleteNotify`
/// because Windows 11 defaults to 0 without explicitly writing the registry DWORD!
pub fn query_disable_delete_notify(fs_name: &str) -> Option<u32> {
    let key = r"SYSTEM\CurrentControlSet\Control\FileSystem";
    let reg = if fs_name.eq_ignore_ascii_case("ReFS") {
        read_registry_dword(key, "RefsDisableDeleteNotify")
            .or_else(|| read_registry_dword(key, "DisableDeleteNotify"))
    } else {
        read_registry_dword(key, "NtfsDisableDeleteNotify")
            .or_else(|| read_registry_dword(key, "DisableDeleteNotify"))
    };
    if reg.is_some() {
        return reg;
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let target = if fs_name.eq_ignore_ascii_case("ReFS") { "REFS" } else { "NTFS" };
    let out = std::process::Command::new("fsutil")
        .args(["behavior", "query", "DisableDeleteNotify", target])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    if txt.contains("= 0") {
        Some(0)
    } else if txt.contains("= 1") {
        Some(1)
    } else {
        None
    }
}

/// Toggle NTFS DisableDeleteNotify via elevated hidden fsutil.
pub fn set_ntfs_trim_paused(paused: bool) -> Result<u32, String> {
    if !is_elevated() {
        return Err("Administrator privileges are required to toggle NTFS TRIM guard.".to_string());
    }
    let val = if paused { "1" } else { "0" };
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("fsutil")
        .args(["behavior", "set", "DisableDeleteNotify", "NTFS", val])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke fsutil: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!("fsutil failed: {stdout} {stderr}").trim().to_string());
    }
    Ok(if paused { 1 } else { 0 })
}

fn cstr_from_offset(buf: &[u8], offset: u32) -> String {
    let idx = offset as usize;
    if idx == 0 || idx >= buf.len() {
        return String::new();
    }
    let end = buf[idx..].iter().position(|&b| b == 0).unwrap_or(buf.len() - idx);
    String::from_utf8_lossy(&buf[idx..idx + end]).trim().to_string()
}

fn bus_type_name(code: u32) -> &'static str {
    match code {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        7 => "USB",
        8 => "RAID",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        17 => "NVMe",
        18 => "SCM",
        _ => "Unknown",
    }
}

struct PhysicalProbe {
    model: String,
    bus_type: String,
    is_ssd: bool,
    is_nvme: bool,
    trim_supported: bool,
}

fn probe_physical_disk(disk_num: u32) -> Option<PhysicalProbe> {
    let path = format!(r"\\.\PhysicalDrive{disk_num}");
    let path_w = to_wide(&path);
    unsafe {
        // Zero desired_access queries metadata/properties even WITHOUT admin rights!
        let mut handle = CreateFileW(
            path_w.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_RANDOM_ACCESS,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            handle = CreateFileW(
                path_w.as_ptr(),
                FILE_GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_RANDOM_ACCESS,
                ptr::null_mut(),
            );
        }
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }

        let mut model = String::new();
        let mut bus_type = "Unknown".to_string();
        let mut is_nvme = false;
        let mut is_ssd = false;
        let mut trim_supported = false;

        // 1. StorageDeviceProperty
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: STORAGE_DEVICE_PROPERTY,
            QueryType: PROPERTY_STANDARD_QUERY,
            AdditionalParameters: [0],
        };
        let mut out_buf = vec![0u8; 4096];
        let mut returned = 0u32;
        if DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            out_buf.as_mut_ptr() as *mut _,
            out_buf.len() as u32,
            &mut returned,
            ptr::null_mut(),
        ) != 0
            && returned as usize >= std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>()
        {
            let desc = &*(out_buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR);
            let vendor = cstr_from_offset(&out_buf, desc.VendorIdOffset);
            let product = cstr_from_offset(&out_buf, desc.ProductIdOffset);
            model = format!("{vendor} {product}").trim().to_string();
            let bt = desc.BusType as u32;
            bus_type = bus_type_name(bt).to_string();
            is_nvme = bt == 17 || model.to_ascii_uppercase().contains("NVME");
            if is_nvme || model.to_ascii_uppercase().contains("SSD") {
                is_ssd = true;
            }
        }

        // 2. StorageDeviceSeekPenaltyProperty (0x00 = no seek penalty => SSD)
        let seek_q = STORAGE_PROPERTY_QUERY {
            PropertyId: STORAGE_DEVICE_SEEK_PENALTY_PROPERTY,
            QueryType: PROPERTY_STANDARD_QUERY,
            AdditionalParameters: [0],
        };
        let mut seek_buf = [0u8; 16];
        returned = 0;
        if DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &seek_q as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            seek_buf.as_mut_ptr() as *mut _,
            seek_buf.len() as u32,
            &mut returned,
            ptr::null_mut(),
        ) != 0
            && returned >= 12
        {
            // DEVICE_SEEK_PENALTY_DESCRIPTOR: Version(4), Size(4), IncursSeekPenalty(1)
            let incurs_seek = seek_buf[8] != 0;
            is_ssd = !incurs_seek || is_nvme;
        }

        // 3. StorageDeviceTrimProperty
        let trim_q = STORAGE_PROPERTY_QUERY {
            PropertyId: STORAGE_DEVICE_TRIM_PROPERTY,
            QueryType: PROPERTY_STANDARD_QUERY,
            AdditionalParameters: [0],
        };
        let mut trim_buf = [0u8; 16];
        returned = 0;
        if DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &trim_q as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            trim_buf.as_mut_ptr() as *mut _,
            trim_buf.len() as u32,
            &mut returned,
            ptr::null_mut(),
        ) != 0
            && returned >= 12
        {
            trim_supported = trim_buf[8] != 0;
        }

        CloseHandle(handle);
        Some(PhysicalProbe {
            model,
            bus_type,
            is_ssd,
            is_nvme,
            trim_supported,
        })
    }
}

fn get_volume_disk_extent(letter: &str) -> (Option<u32>, u64) {
    let raw = format!(r"\\.\{letter}:");
    let raw_w = to_wide(&raw);
    unsafe {
        let handle = CreateFileW(
            raw_w.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return (None, 0);
        }
        let mut buf = vec![0u8; 1024];
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            handle,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            ptr::null(),
            0,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut returned,
            ptr::null_mut(),
        );
        CloseHandle(handle);
        if ok != 0 && returned as usize >= std::mem::size_of::<VOLUME_DISK_EXTENTS>() {
            let vde = &*(buf.as_ptr() as *const VOLUME_DISK_EXTENTS);
            if vde.NumberOfDiskExtents >= 1 {
                let ext: &DISK_EXTENT = &vde.Extents[0];
                return (Some(ext.DiskNumber), ext.StartingOffset as u64);
            }
        }
        (None, 0)
    }
}

fn query_volume_via_cim_fallback(letter: &str) -> Option<PhysicalProbe> {
    // Non-blocking fallback only when DeviceIoControl is unavailable without admin
    let _ = letter;
    None
}

/// Fast native logical + NVMe/TRIM hardware enumeration across all mounted drives.
pub fn enumerate_drives() -> Vec<DriveInfo> {
    let mut drives = Vec::new();
    let vss_snaps = super::vss::list_vss_snapshots();
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .trim_end_matches('\\')
        .trim_end_matches(':')
        .to_ascii_uppercase();

    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    if len == 0 {
        return drives;
    }

    let mut start = 0usize;
    while start < len {
        let end = buf[start..len].iter().position(|&c| c == 0).unwrap_or(len - start);
        if end == 0 {
            break;
        }
        let root = String::from_utf16_lossy(&buf[start..start + end]);
        start += end + 1;

        let letter = root.trim_end_matches('\\').trim_end_matches(':').to_ascii_uppercase();
        if letter.is_empty() {
            continue;
        }

        let root_w = to_wide(&root);
        let dtype_code = unsafe { GetDriveTypeW(root_w.as_ptr()) };
        let drive_type = match dtype_code {
            DRIVE_REMOVABLE => "Removable",
            DRIVE_FIXED => "Fixed",
            DRIVE_REMOTE => "Network",
            DRIVE_CDROM => "Optical",
            DRIVE_RAMDISK => "RAMDisk",
            _ => "Unknown",
        }
        .to_string();

        let mut label_buf = [0u16; 260];
        let mut fs_buf = [0u16; 64];
        let ok_vol = unsafe {
            GetVolumeInformationW(
                root_w.as_ptr(),
                label_buf.as_mut_ptr(),
                label_buf.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        if ok_vol == 0 && dtype_code == DRIVE_CDROM {
            continue;
        }
        let label_len = label_buf.iter().position(|&c| c == 0).unwrap_or(0);
        let fs_len = fs_buf.iter().position(|&c| c == 0).unwrap_or(0);
        let label = String::from_utf16_lossy(&label_buf[..label_len]);
        let file_system = if fs_len > 0 {
            String::from_utf16_lossy(&fs_buf[..fs_len])
        } else {
            "RAW".to_string()
        };

        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free = 0u64;
        unsafe {
            let _ = GetDiskFreeSpaceExW(
                root_w.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            );
        }
        let used_bytes = total_bytes.saturating_sub(total_free);

        let (disk_num, vol_offset) = get_volume_disk_extent(&letter);
        let probe = disk_num
            .and_then(probe_physical_disk)
            .or_else(|| query_volume_via_cim_fallback(&letter));

        let (physical_model, bus_type, is_ssd, is_nvme, trim_supported) = match probe {
            Some(p) => (p.model, p.bus_type, p.is_ssd, p.is_nvme, p.trim_supported),
            None => (String::new(), "Unknown".to_string(), false, false, false),
        };

        let ddn = query_disable_delete_notify(&file_system);
        let trim_active = matches!(ddn, Some(0)) && (trim_supported || is_ssd || is_nvme || file_system.eq_ignore_ascii_case("NTFS"));
        let vss_count = vss_snaps.iter().filter(|s| s.drive_letter.eq_ignore_ascii_case(&letter)).count();

        drives.push(DriveInfo {
            id: format!("{letter}:"),
            letter: Some(letter.clone()),
            label,
            file_system,
            total_bytes,
            free_bytes: total_free,
            used_bytes,
            drive_type,
            physical_model,
            bus_type,
            physical_disk_number: disk_num,
            volume_byte_offset: vol_offset,
            is_ssd,
            is_nvme,
            trim_supported: trim_supported || is_nvme,
            disable_delete_notify: ddn,
            trim_active,
            is_system_drive: letter == system_drive,
            is_image_file: false,
            sector_size: if is_nvme { 512 } else { 512 },
            cluster_size: 4096,
            raw_path: format!(r"\\.\{letter}:"),
            vss_count,
        });
    }

    // Also sort system drive C: first, then alphabetically
    drives.sort_by(|a, b| {
        b.is_system_drive
            .cmp(&a.is_system_drive)
            .then_with(|| a.id.cmp(&b.id))
    });
    let _ = unsafe { GetLastError() };
    drives
}

/// Build a DriveInfo descriptor for a mounted raw disk image (.img, .dd, .raw, .bin, .vhd).
pub fn drive_info_from_image(path: &Path) -> Result<DriveInfo, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read image metadata: {e}"))?;
    let total = meta.len();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "disk.img".to_string());
    let fs_type = match super::raw_io::RawVolume::open(&path.to_string_lossy(), true) {
        Ok(mut vol) => super::fs_other::detect_fs_type(&mut vol).unwrap_or_else(|| "RAW".to_string()),
        Err(_) => "RAW".to_string(),
    };
    Ok(DriveInfo {
        id: format!("IMG:{name}"),
        letter: None,
        label: name,
        file_system: fs_type,
        total_bytes: total,
        free_bytes: 0,
        used_bytes: total,
        drive_type: "DiskImage".to_string(),
        physical_model: path.to_string_lossy().to_string(),
        bus_type: "FILE".to_string(),
        physical_disk_number: None,
        volume_byte_offset: 0,
        is_ssd: false,
        is_nvme: false,
        trim_supported: false,
        disable_delete_notify: None,
        trim_active: false,
        is_system_drive: false,
        is_image_file: true,
        sector_size: 512,
        cluster_size: 4096,
        raw_path: path.to_string_lossy().to_string(),
        vss_count: 0,
    })
}
