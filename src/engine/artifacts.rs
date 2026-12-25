use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    categorize_extension, extract_extension, make_item_id, unix_to_iso, HealthStatus,
    RecoveredItem, RecoverySource,
};

/// Scans TRIM-immune live application artifact caches (Office/LibreOffice AutoRecover,
/// VS Code / Notepad++ backups, Temp, and Windows Thumbcache JPEG/PNG entries).
pub fn scan_app_artifacts(
    drive_id: &str,
    drive_letter: Option<&str>,
    max_items: usize,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let mut out = Vec::new();
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    let temp_dir = std::env::temp_dir();

    let mut dirs: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(ref la) = local_app {
        dirs.push((la.join(r"Microsoft\Office\UnsavedFiles"), "MS Office UnsavedFiles"));
        dirs.push((la.join(r"Temp"), "Windows User Temp"));
    }
    if let Some(ref ad) = app_data {
        dirs.push((ad.join(r"Microsoft\Word"), "MS Word AutoRecover"));
        dirs.push((ad.join(r"Microsoft\Excel"), "MS Excel AutoRecover"));
        dirs.push((ad.join(r"Microsoft\PowerPoint"), "MS PowerPoint AutoRecover"));
        dirs.push((ad.join(r"LibreOffice\4\user\backup"), "LibreOffice Backup"));
        dirs.push((ad.join(r"Notepad++\backup"), "Notepad++ Unsaved Backup"));
        dirs.push((ad.join(r"Code\Backups"), "VS Code Hot-Exit Backup"));
    }
    dirs.push((temp_dir, "System Temp"));

    // Filter to target drive if specified
    let drv_prefix = drive_letter.map(|d| format!("{}:", d.trim_end_matches('\\').trim_end_matches(':')).to_ascii_lowercase());

    for (dir, label) in dirs {
        if cancel.load(Ordering::Relaxed) || out.len() >= max_items {
            break;
        }
        if !dir.exists() {
            continue;
        }
        if let Some(ref pfx) = drv_prefix {
            if !dir.to_string_lossy().to_ascii_lowercase().starts_with(pfx) {
                continue;
            }
        }
        walk_artifact_dir(&dir, label, drive_id, 0, max_items, cancel, &mut out);
    }

    // Windows Explorer Thumbcache (*.db) parser (extracts embedded JPEG/PNG thumbnails of deleted photos!)
    if let Some(ref la) = local_app {
        let tc_dir = la.join(r"Microsoft\Windows\Explorer");
        if tc_dir.exists() {
            if let Some(ref pfx) = drv_prefix {
                if tc_dir.to_string_lossy().to_ascii_lowercase().starts_with(pfx) {
                    scan_thumbcache_dir(&tc_dir, drive_id, max_items.saturating_sub(out.len()).min(200), cancel, &mut out);
                }
            }
        }
    }

    out
}

fn walk_artifact_dir(
    dir: &Path,
    label: &str,
    drive_id: &str,
    depth: usize,
    max_items: usize,
    cancel: &AtomicBool,
    out: &mut Vec<RecoveredItem>,
) {
    if depth > 3 || out.len() >= max_items || cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        if out.len() >= max_items || cancel.load(Ordering::Relaxed) {
            break;
        }
        let path = ent.path();
        let Ok(meta) = ent.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk_artifact_dir(&path, label, drive_id, depth + 1, max_items, cancel, out);
            continue;
        }
        let size = meta.len();
        if size == 0 || size > 200 * 1024 * 1024 {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        let ext = extract_extension(&name);
        let lower = name.to_ascii_lowercase();
        let interesting = matches!(
            ext.as_str(),
            "asd" | "wbk" | "xar" | "bak" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx"
                | "pdf" | "txt" | "md" | "json" | "jpg" | "jpeg" | "png" | "webp" | "zip" | "7z" | "rar"
                | "rs" | "py" | "js" | "cs" | "html" | "sql" | "csv" | "log"
        ) || lower.contains("backup") || lower.contains("recover") || lower.contains("autorecovery");
        if !interesting {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| unix_to_iso(d.as_secs() as i64));

        out.push(RecoveredItem {
            id: make_item_id(RecoverySource::AppArtifact, drive_id, &path.to_string_lossy()),
            name,
            full_path: path.to_string_lossy().to_string(),
            parent_path: dir.to_string_lossy().to_string(),
            ext: ext.clone(),
            category: categorize_extension(&ext).to_string(),
            size,
            is_dir: false,
            created: None,
            modified,
            deleted_at: None,
            source: RecoverySource::AppArtifact,
            health: HealthStatus::Excellent,
            health_pct: 95,
            trim_status: "immune_artifact".to_string(),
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
            notes: format!("TRIM-immune live cache artifact ({label})"),
        });
    }
}

/// Parses Windows `thumbcache_*.db` (`CMMM` magic) to surface intact cached photo thumbnails.
fn scan_thumbcache_dir(
    tc_dir: &Path,
    drive_id: &str,
    max_entries: usize,
    cancel: &AtomicBool,
    out: &mut Vec<RecoveredItem>,
) {
    let Ok(rd) = fs::read_dir(tc_dir) else {
        return;
    };
    let mut added = 0usize;
    for ent in rd.flatten() {
        if added >= max_entries || cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if !name.to_ascii_lowercase().starts_with("thumbcache_") || !name.to_ascii_lowercase().ends_with(".db") {
            continue;
        }
        let path = ent.path();
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if bytes.len() < 32 || &bytes[0..4] != b"CMMM" {
            continue;
        }
        let mut pos = 24usize;
        let db_tag = name.trim_end_matches(".db");
        while pos + 56 <= bytes.len() && added < max_entries && !cancel.load(Ordering::Relaxed) {
            let sig = &bytes[pos..pos + 4];
            if sig != b"CMMM" {
                break;
            }
            let entry_sz = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap_or([0; 4])) as usize;
            let data_sz = u32::from_le_bytes(bytes[pos + 24..pos + 28].try_into().unwrap_or([0; 4])) as usize;
            if entry_sz < 56 || pos + entry_sz > bytes.len() {
                break;
            }
            if data_sz > 256 && data_sz < entry_sz {
                let d_start = pos + entry_sz - data_sz;
                let payload = &bytes[d_start..d_start + data_sz];
                let ext = if payload.starts_with(&[0xFF, 0xD8, 0xFF]) {
                    Some("jpg")
                } else if payload.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
                    Some("png")
                } else if payload.starts_with(b"BM") {
                    Some("bmp")
                } else {
                    None
                };
                if let Some(e) = ext {
                    use base64::engine::general_purpose::STANDARD as B64;
                    use base64::Engine;
                    let thumb_name = format!("{db_tag}_{pos:06X}.{e}");
                    out.push(RecoveredItem {
                        id: make_item_id(RecoverySource::AppArtifact, drive_id, &format!("tc_{name}_{pos}")),
                        name: thumb_name.clone(),
                        full_path: format!(r"{drive_id}\[Thumbcache]\{thumb_name}"),
                        parent_path: format!(r"{drive_id}\[Thumbcache]"),
                        ext: e.to_string(),
                        category: "images".to_string(),
                        size: data_sz as u64,
                        is_dir: false,
                        created: None,
                        modified: None,
                        deleted_at: None,
                        source: RecoverySource::AppArtifact,
                        health: HealthStatus::Good,
                        health_pct: 88,
                        trim_status: "immune_thumbcache".to_string(),
                        resident: true,
                        mft_record: None,
                        data_runs: Vec::new(),
                        cluster_size: 4096,
                        source_drive: drive_id.to_string(),
                        physical_offset: Some(d_start as u64),
                        vss_path: None,
                        real_source_path: None,
                        resident_bytes_b64: Some(B64.encode(payload)),
                        compressed: false,
                        notes: format!("Cached thumbnail extracted from Windows {name} (TRIM-immune)"),
                    });
                    added += 1;
                }
            }
            pos += entry_sz;
        }
    }
}
