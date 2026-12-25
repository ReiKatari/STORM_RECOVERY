use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::raw_io::RawVolume;
use super::{
    categorize_extension, extract_extension, filetime_to_iso, make_item_id, DataRun, HealthStatus,
    RecoveredItem, RecoverySource,
};

const FILE_GENERIC_READ: u32 = 0x8000_0000;
const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;

#[repr(C)]
struct UsnJournalDataV0 {
    usn_journal_id: u64,
    first_usn: i64,
    next_usn: i64,
    lowest_valid_usn: i64,
    max_usn: i64,
    maximum_size: u64,
    allocation_delta: u64,
}

#[repr(C)]
struct ReadUsnJournalDataV0 {
    start_usn: i64,
    reason_mask: u32,
    return_only_on_close: u32,
    timeout: u64,
    bytes_to_wait_for: u64,
    usn_journal_id: u64,
}

/// Scans live NTFS / ReFS USN Change Journal via FSCTL_READ_USN_JOURNAL for deletion events.
pub fn scan_live_usn_journal(
    drive_letter: &str,
    drive_id: &str,
    source: RecoverySource,
    max_items: usize,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let mut out = Vec::new();
    let clean = drive_letter.trim_end_matches('\\').trim_end_matches(':');
    let vol_path = format!(r"\\.\{clean}:");
    let wide: Vec<u16> = std::ffi::OsStr::new(&vol_path)
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return out;
        }

        let mut jdata = UsnJournalDataV0 {
            usn_journal_id: 0,
            first_usn: 0,
            next_usn: 0,
            lowest_valid_usn: 0,
            max_usn: 0,
            maximum_size: 0,
            allocation_delta: 0,
        };
        let mut returned = 0u32;
        let ok_q = DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            ptr::null(),
            0,
            &mut jdata as *mut _ as *mut _,
            std::mem::size_of::<UsnJournalDataV0>() as u32,
            &mut returned,
            ptr::null_mut(),
        );
        if ok_q == 0 || jdata.usn_journal_id == 0 {
            CloseHandle(handle);
            return out;
        }

        // Start from recent tail of journal for instant responsiveness
        let start_usn = (jdata.next_usn - 32 * 1024 * 1024).max(jdata.first_usn);
        let mut req = ReadUsnJournalDataV0 {
            start_usn,
            reason_mask: USN_REASON_FILE_DELETE,
            return_only_on_close: 0,
            timeout: 0,
            bytes_to_wait_for: 0,
            usn_journal_id: jdata.usn_journal_id,
        };
        let mut buf = vec![0u8; 64 * 1024];
        let mut seen = HashSet::new();
        let mut loops = 0u32;

        while out.len() < max_items && loops < 120 && !cancel.load(Ordering::Relaxed) {
            loops += 1;
            returned = 0;
            let ok_r = DeviceIoControl(
                handle,
                FSCTL_READ_USN_JOURNAL,
                &req as *const _ as *const _,
                std::mem::size_of::<ReadUsnJournalDataV0>() as u32,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut returned,
                ptr::null_mut(),
            );
            if ok_r == 0 || returned <= 8 {
                break;
            }
            let next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
            if next_usn <= req.start_usn {
                break;
            }
            req.start_usn = next_usn;

            let mut off = 8usize;
            while off + 60 <= returned as usize && out.len() < max_items {
                let rec_len = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap_or([0; 4])) as usize;
                if rec_len < 60 || off + rec_len > returned as usize {
                    break;
                }
                let rec = &buf[off..off + rec_len];
                let major = u16::from_le_bytes([rec[4], rec[5]]);
                if major == 2 {
                    let file_ref = u64::from_le_bytes(rec[8..16].try_into().unwrap_or([0; 8])) & 0x0000_FFFF_FFFF_FFFF;
                    let parent_ref = u64::from_le_bytes(rec[16..24].try_into().unwrap_or([0; 8])) & 0x0000_FFFF_FFFF_FFFF;
                    let ts_ft = u64::from_le_bytes(rec[32..40].try_into().unwrap_or([0; 8]));
                    let reason = u32::from_le_bytes(rec[40..44].try_into().unwrap_or([0; 4]));
                    let file_attrs = u32::from_le_bytes(rec[52..56].try_into().unwrap_or([0; 4]));
                    let name_len = u16::from_le_bytes([rec[56], rec[57]]) as usize;
                    let name_off = u16::from_le_bytes([rec[58], rec[59]]) as usize;
                    if (reason & USN_REASON_FILE_DELETE) != 0 && name_off + name_len <= rec.len() && name_len >= 2 {
                        let mut u16s = Vec::with_capacity(name_len / 2);
                        for ch in rec[name_off..name_off + name_len].chunks_exact(2) {
                            u16s.push(u16::from_le_bytes([ch[0], ch[1]]));
                        }
                        let name = String::from_utf16_lossy(&u16s);
                        let lower = name.to_ascii_lowercase();
                        if !lower.ends_with(".tmp")
                            && !name.starts_with("~$")
                            && seen.insert(format!("{file_ref}:{lower}"))
                        {
                            let is_dir = (file_attrs & 0x10) != 0;
                            let ext = if is_dir { String::new() } else { extract_extension(&name) };
                            let del_iso = filetime_to_iso(ts_ft);
                            out.push(RecoveredItem {
                                id: make_item_id(source, drive_id, &format!("usn_{file_ref}_{name}")),
                                name: name.clone(),
                                full_path: format!(r"{drive_id}\[USN_Dir_{parent_ref}]\{name}"),
                                parent_path: format!(r"{drive_id}\[USN_Dir_{parent_ref}]"),
                                ext: ext.clone(),
                                category: if is_dir { "folders".to_string() } else { categorize_extension(&ext).to_string() },
                                size: 0,
                                is_dir,
                                created: None,
                                modified: del_iso.clone(),
                                deleted_at: del_iso,
                                source,
                                health: HealthStatus::Partial,
                                health_pct: 35,
                                trim_status: "journal_metadata".to_string(),
                                resident: false,
                                mft_record: Some(file_ref),
                                data_runs: Vec::new(),
                                cluster_size: 4096,
                                source_drive: drive_id.to_string(),
                                physical_offset: None,
                                vss_path: None,
                                real_source_path: None,
                                resident_bytes_b64: None,
                                compressed: false,
                                notes: format!("Deletion recorded in live USN Change Journal (ref #{file_ref})"),
                            });
                        }
                    }
                }
                off += rec_len;
            }
        }
        CloseHandle(handle);
    }
    out
}

/// Scans NTFS `$LogFile` (MFT Record 2 - always allocated, NEVER TRIMmed!) for embedded
/// `FILE` snapshots containing resident deleted file data.
pub fn scan_logfile_records(
    vol: &mut RawVolume,
    logfile_runs: &[DataRun],
    cluster_size: usize,
    _sector_size: usize,
    drive_id: &str,
    live_ids: &HashSet<u64>,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let mut out = Vec::new();
    let mut seen_names = HashSet::new();
    let max_scan = 32 * 1024 * 1024usize; // Cap at 32 MB for fast scans
    let mut scanned = 0usize;

    for run in logfile_runs {
        if scanned >= max_scan || cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(lcn) = run.lcn else { continue };
        let run_bytes = (run.length as usize).saturating_mul(cluster_size);
        let take = run_bytes.min(max_scan - scanned);
        let off = (lcn as u64).saturating_mul(cluster_size as u64);
        let Ok(data) = vol.read_vec(off, take) else {
            continue;
        };
        scanned += data.len();

        // Scan 4 KB RCRD pages for embedded resident $FILE_NAME + $DATA fragments
        let mut i = 0usize;
        while i + 256 <= data.len() && out.len() < 500 && !cancel.load(Ordering::Relaxed) {
            if &data[i..i + 4] == b"FILE" {
                let slice_end = (i + 1024).min(data.len());
                let rec = &data[i..slice_end];
                if let Some((mft_ref, name, payload)) = extract_logfile_resident_file(rec) {
                    if !mft_ref.map(|r| live_ids.contains(&r)).unwrap_or(false)
                        && !name.starts_with('$')
                        && seen_names.insert(name.to_ascii_lowercase())
                    {
                        let ext = extract_extension(&name);
                        let sz = payload.len() as u64;
                        out.push(RecoveredItem {
                            id: make_item_id(RecoverySource::NtfsLogFile, drive_id, &format!("log_{i}_{name}")),
                            name: name.clone(),
                            full_path: format!(r"{drive_id}\[LogFile_Snapshot]\{name}"),
                            parent_path: format!(r"{drive_id}\[LogFile_Snapshot]"),
                            ext: ext.clone(),
                            category: categorize_extension(&ext).to_string(),
                            size: sz,
                            is_dir: false,
                            created: None,
                            modified: None,
                            deleted_at: None,
                            source: RecoverySource::NtfsLogFile,
                            health: HealthStatus::Excellent,
                            health_pct: 96,
                            trim_status: "immune_logfile".to_string(),
                            resident: true,
                            mft_record: mft_ref,
                            data_runs: Vec::new(),
                            cluster_size: cluster_size as u32,
                            source_drive: drive_id.to_string(),
                            physical_offset: Some(off + i as u64),
                            vss_path: None,
                            real_source_path: None,
                            resident_bytes_b64: Some(B64.encode(&payload)),
                            compressed: false,
                            notes: "TRIM-immune resident file recovered from NTFS $LogFile RCRD snapshot".to_string(),
                        });
                    }
                }
                i += 1024;
            } else {
                i += 8;
            }
        }
    }
    out
}

fn extract_logfile_resident_file(rec: &[u8]) -> Option<(Option<u64>, String, Vec<u8>)> {
    if rec.len() < 96 || &rec[0..4] != b"FILE" {
        return None;
    }
    let first_attr = u16::from_le_bytes([rec[20], rec[21]]) as usize;
    if first_attr < 42 || first_attr >= rec.len() {
        return None;
    }
    let rec_num = if rec.len() >= 48 {
        Some(u32::from_le_bytes(rec[44..48].try_into().ok()?) as u64)
    } else {
        None
    };

    let mut name = String::new();
    let mut payload: Option<Vec<u8>> = None;
    let mut off = first_attr;
    while off + 16 <= rec.len() {
        let attr_type = u32::from_le_bytes(rec[off..off + 4].try_into().ok()?);
        if attr_type == 0xFFFF_FFFF || attr_type == 0 {
            break;
        }
        let attr_len = u32::from_le_bytes(rec[off + 4..off + 8].try_into().ok()?) as usize;
        if attr_len < 16 || off + attr_len > rec.len() {
            break;
        }
        let non_res = rec[off + 8] != 0;
        let s = &rec[off..off + attr_len];
        if attr_type == 0x30 && !non_res && attr_len >= 24 {
            let vo = u16::from_le_bytes([s[20], s[21]]) as usize;
            let vl = u32::from_le_bytes(s[16..20].try_into().unwrap_or([0; 4])) as usize;
            if vo + vl <= attr_len && vl >= 66 {
                let v = &s[vo..vo + vl];
                let nlen = v[64] as usize;
                if nlen >= 2 && 66 + nlen * 2 <= v.len() {
                    let mut u = Vec::with_capacity(nlen);
                    for ch in v[66..66 + nlen * 2].chunks_exact(2) {
                        u.push(u16::from_le_bytes([ch[0], ch[1]]));
                    }
                    let cand = String::from_utf16_lossy(&u);
                    if cand.chars().all(|c| !c.is_control() && c != '\0') {
                        name = cand;
                    }
                }
            }
        } else if attr_type == 0x80 && !non_res && s[9] == 0 && attr_len >= 24 {
            let vo = u16::from_le_bytes([s[20], s[21]]) as usize;
            let vl = u32::from_le_bytes(s[16..20].try_into().unwrap_or([0; 4])) as usize;
            if vo + vl <= attr_len && vl > 0 {
                payload = Some(s[vo..vo + vl].to_vec());
            }
        }
        off += attr_len;
    }

    if name.is_empty() {
        return None;
    }
    Some((rec_num, name, payload?))
}
