use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    categorize_extension, extract_extension, filetime_to_iso, make_item_id, HealthStatus,
    RecoveredItem, RecoverySource,
};

#[derive(Debug, Clone)]
pub struct RecycleHeader {
    pub version: u64,
    pub original_size: u64,
    pub deleted_filetime: u64,
    pub original_path: String,
}

/// Parses Windows Recycle Bin `$I` metadata header (supports both v1 Vista-Win8 and v2 Win10/11).
pub fn parse_i_file(bytes: &[u8]) -> Option<RecycleHeader> {
    if bytes.len() < 28 {
        return None;
    }
    let version = u64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let original_size = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let deleted_filetime = u64::from_le_bytes(bytes[16..24].try_into().ok()?);

    let utf16_slice = match version {
        1 => &bytes[24..],
        2 => {
            if bytes.len() < 28 {
                return None;
            }
            let char_len = u32::from_le_bytes(bytes[24..28].try_into().ok()?) as usize;
            let end = (28 + char_len.saturating_mul(2)).min(bytes.len());
            &bytes[28..end]
        }
        _ => return None,
    };

    let mut units = Vec::with_capacity(utf16_slice.len() / 2);
    for chunk in utf16_slice.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    let original_path = String::from_utf16_lossy(&units).trim().to_string();
    if original_path.is_empty() {
        return None;
    }
    Some(RecycleHeader {
        version,
        original_size,
        deleted_filetime,
        original_path,
    })
}

fn split_parent_name(full_path: &str) -> (String, String) {
    let trimmed = full_path.trim_end_matches('\\');
    match trimmed.rsplit_once('\\') {
        Some((parent, name)) => (parent.to_string(), name.to_string()),
        None => (String::new(), trimmed.to_string()),
    }
}

/// Scans `<drive>:\$Recycle.Bin` across all accessible SID folders (100% TRIM-immune).
pub fn scan_recycle_bin(
    drive_letter: &str,
    target_subdir: Option<&str>,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let clean = drive_letter.trim_end_matches('\\').trim_end_matches(':');
    let rb_root = PathBuf::from(format!(r"{clean}:\$Recycle.Bin"));
    scan_recycle_bin_dir(&rb_root, &format!("{clean}:"), target_subdir, cancel)
}

/// Scans an explicit Recycle Bin root folder (also used directly in unit tests).
pub fn scan_recycle_bin_dir(
    rb_root: &Path,
    drive_id: &str,
    target_subdir: Option<&str>,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let mut results = Vec::new();
    let Ok(sid_entries) = fs::read_dir(rb_root) else {
        return results;
    };
    let filter_norm = target_subdir.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());

    for sid_entry in sid_entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let sid_path = sid_entry.path();
        if !sid_path.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&sid_path) else {
            continue;
        };
        for ent in files.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let fname = ent.file_name().to_string_lossy().to_string();
            if !fname.starts_with("$I") {
                continue;
            }
            let i_path = ent.path();
            let Ok(bytes) = fs::read(&i_path) else {
                continue;
            };
            let Some(hdr) = parse_i_file(&bytes) else {
                continue;
            };
            if let Some(ref flt) = filter_norm {
                if !hdr.original_path.to_ascii_lowercase().starts_with(flt) {
                    continue;
                }
            }
            let suffix = &fname[2..];
            let r_name = format!("$R{suffix}");
            let r_path = sid_path.join(&r_name);
            if !r_path.exists() {
                continue;
            }
            let meta = fs::metadata(&r_path).ok();
            let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let actual_size = meta.as_ref().map(|m| m.len()).unwrap_or(hdr.original_size);
            let (parent, name) = split_parent_name(&hdr.original_path);
            let ext = if is_dir { String::new() } else { extract_extension(&name) };
            let deleted_iso = filetime_to_iso(hdr.deleted_filetime);

            results.push(RecoveredItem {
                id: make_item_id(RecoverySource::RecycleBin, drive_id, &r_path.to_string_lossy()),
                name,
                full_path: hdr.original_path.clone(),
                parent_path: parent,
                ext: ext.clone(),
                category: if is_dir {
                    "folders".to_string()
                } else {
                    categorize_extension(&ext).to_string()
                },
                size: if is_dir { hdr.original_size } else { actual_size.max(hdr.original_size) },
                is_dir,
                created: None,
                modified: deleted_iso.clone(),
                deleted_at: deleted_iso.clone(),
                source: RecoverySource::RecycleBin,
                health: HealthStatus::Excellent,
                health_pct: 100,
                trim_status: "immune_recycle".to_string(),
                resident: false,
                mft_record: None,
                data_runs: Vec::new(),
                cluster_size: 4096,
                source_drive: drive_id.to_string(),
                physical_offset: None,
                vss_path: None,
                real_source_path: Some(r_path.to_string_lossy().to_string()),
                resident_bytes_b64: None,
                compressed: false,
                notes: format!("Recycle Bin $I v{} intact payload", hdr.version),
            });

            if is_dir {
                walk_recycled_dir(&r_path, &hdr.original_path, drive_id, deleted_iso.as_deref(), cancel, &mut results, 0);
            }
        }
    }
    results
}

fn walk_recycled_dir(
    real_dir: &Path,
    orig_dir: &str,
    drive_id: &str,
    deleted_iso: Option<&str>,
    cancel: &AtomicBool,
    out: &mut Vec<RecoveredItem>,
    depth: usize,
) {
    if depth > 12 || out.len() > 25_000 || cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(rd) = fs::read_dir(real_dir) else {
        return;
    };
    for ent in rd.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        let orig_full = format!("{}\\{}", orig_dir.trim_end_matches('\\'), name);
        let meta = ent.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let ext = if is_dir { String::new() } else { extract_extension(&name) };
        let modified = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| super::unix_to_iso(d.as_secs() as i64));

        out.push(RecoveredItem {
            id: make_item_id(RecoverySource::RecycleBin, drive_id, &path.to_string_lossy()),
            name,
            full_path: orig_full.clone(),
            parent_path: orig_dir.to_string(),
            ext: ext.clone(),
            category: if is_dir { "folders".to_string() } else { categorize_extension(&ext).to_string() },
            size,
            is_dir,
            created: None,
            modified,
            deleted_at: deleted_iso.map(|s| s.to_string()),
            source: RecoverySource::RecycleBin,
            health: HealthStatus::Excellent,
            health_pct: 100,
            trim_status: "immune_recycle".to_string(),
            resident: false,
            mft_record: None,
            data_runs: Vec::new(),
            cluster_size: 4096,
            source_drive: drive_id.to_string(),
            physical_offset: None,
            vss_path: None,
            real_source_path: Some(path.to_string_lossy().to_string()),
            resident_bytes_b64: None,
            compressed: false,
            notes: "Nested item inside recycled folder".to_string(),
        });

        if is_dir {
            walk_recycled_dir(&path, &orig_full, drive_id, deleted_iso, cancel, out, depth + 1);
        }
    }
}
