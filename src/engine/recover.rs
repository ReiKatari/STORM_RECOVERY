use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};

use super::preview::read_item_bytes;
use super::{RecoveredFileOutcome, RecoveredItem, RecoveryResult, ScanSessionFile};

/// Returns true if destination directory lies on the same drive letter as source drive.
pub fn is_same_drive_overwrite_risk(source_drive: &str, dest_dir: &str) -> bool {
    let s = source_drive.trim().chars().next().map(|c| c.to_ascii_uppercase());
    let d = dest_dir.trim().chars().next().map(|c| c.to_ascii_uppercase());
    match (s, d) {
        (Some(sc), Some(dc)) if sc.is_ascii_alphabetic() && dc.is_ascii_alphabetic() => sc == dc,
        _ => false,
    }
}

fn sanitize_rel_path(full_path: &str) -> PathBuf {
    let stripped = full_path
        .split_once(":\\")
        .map(|(_, rest)| rest)
        .unwrap_or(full_path);
    let mut pb = PathBuf::new();
    for part in stripped.split(['\\', '/']) {
        let clean: String = part
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
                c if c.is_control() => '_',
                _ => c,
            })
            .collect();
        let trimmed = clean.trim().trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            continue;
        }
        pb.push(trimmed);
    }
    if pb.as_os_str().is_empty() {
        pb.push("recovered_file");
    }
    pb
}

fn unique_dest_path(target: &Path) -> PathBuf {
    if !target.exists() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = target.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let cand = parent.join(name);
        if !cand.exists() {
            return cand;
        }
    }
    parent.join(format!("{stem}_{}", std::process::id()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Restores selected files and folders preserving folder hierarchy and computing SHA-256 checksums.
pub fn recover_items(
    items: &[RecoveredItem],
    dest_dir: &Path,
    raw_volume_path: &str,
    is_image_file: bool,
    preserve_structure: bool,
) -> RecoveryResult {
    let start = Instant::now();
    let _ = fs::create_dir_all(dest_dir);
    let mut outcomes = Vec::new();
    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut total_bytes = 0u64;

    for it in items {
        let target = if preserve_structure {
            dest_dir.join(sanitize_rel_path(&it.full_path))
        } else {
            dest_dir.join(sanitize_rel_path(&it.name))
        };

        if it.is_dir {
            match fs::create_dir_all(&target) {
                Ok(_) => {
                    ok_count += 1;
                    outcomes.push(RecoveredFileOutcome {
                        id: it.id.clone(),
                        name: it.name.clone(),
                        dest_path: target.to_string_lossy().to_string(),
                        size: 0,
                        sha256: String::new(),
                        ok: true,
                        error: None,
                    });
                }
                Err(e) => {
                    fail_count += 1;
                    outcomes.push(RecoveredFileOutcome {
                        id: it.id.clone(),
                        name: it.name.clone(),
                        dest_path: target.to_string_lossy().to_string(),
                        size: 0,
                        sha256: String::new(),
                        ok: false,
                        error: Some(format!("Failed to create directory: {e}")),
                    });
                }
            }
            continue;
        }

        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let final_path = unique_dest_path(&target);
        let max_file = (it.size as usize).min(512 * 1024 * 1024).max(1);

        // Fast direct copy for live paths (Recycle Bin, VSS, Shield Vault, App Artifacts)
        let copy_res = if it.resident_bytes_b64.is_none()
            && (it.real_source_path.is_some() || it.vss_path.is_some())
        {
            let src = it.real_source_path.as_deref().or(it.vss_path.as_deref()).unwrap_or("");
            match fs::copy(src, &final_path) {
                Ok(n) => {
                    let digest = fs::read(&final_path)
                        .ok()
                        .filter(|b| b.len() <= 64 * 1024 * 1024)
                        .map(|b| sha256_hex(&b))
                        .unwrap_or_else(|| "skipped-large".to_string());
                    Ok((n, digest))
                }
                Err(e) => Err(format!("Copy failed: {e}")),
            }
        } else {
            match read_item_bytes(it, raw_volume_path, is_image_file, max_file) {
                Ok(bytes) => match File::create(&final_path) {
                    Ok(mut f) => match f.write_all(&bytes) {
                        Ok(_) => {
                            let _ = f.sync_all();
                            let digest = sha256_hex(&bytes);
                            Ok((bytes.len() as u64, digest))
                        }
                        Err(e) => Err(format!("Write failed: {e}")),
                    },
                    Err(e) => Err(format!("Create file failed: {e}")),
                },
                Err(e) => Err(e),
            }
        };

        match copy_res {
            Ok((sz, sha)) => {
                ok_count += 1;
                total_bytes = total_bytes.saturating_add(sz);
                outcomes.push(RecoveredFileOutcome {
                    id: it.id.clone(),
                    name: it.name.clone(),
                    dest_path: final_path.to_string_lossy().to_string(),
                    size: sz,
                    sha256: sha,
                    ok: true,
                    error: None,
                });
            }
            Err(err) => {
                fail_count += 1;
                outcomes.push(RecoveredFileOutcome {
                    id: it.id.clone(),
                    name: it.name.clone(),
                    dest_path: final_path.to_string_lossy().to_string(),
                    size: 0,
                    sha256: String::new(),
                    ok: false,
                    error: Some(err),
                });
            }
        }
    }

    RecoveryResult {
        recovered_count: ok_count,
        failed_count: fail_count,
        total_bytes,
        dest_dir: dest_dir.to_string_lossy().to_string(),
        items: outcomes,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

/// Export scan/recovery report as CSV, JSON, or TXT.
pub fn export_report(items: &[RecoveredItem], dest: &Path, format: &str) -> Result<(), String> {
    let content = match format.to_ascii_lowercase().as_str() {
        "json" => serde_json::to_string_pretty(items)
            .map_err(|e| format!("JSON serialize failed: {e}"))?,
        "csv" => {
            let mut s = String::from("Name,Path,Extension,Category,Size,Source,Health,HealthPct,TRIMStatus,Modified\n");
            for it in items {
                let esc = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
                s.push_str(&format!(
                    "{},{},{},{},{},{},{:?},{},{},{}\n",
                    esc(&it.name),
                    esc(&it.full_path),
                    esc(&it.ext),
                    esc(&it.category),
                    it.size,
                    esc(it.source.as_key()),
                    it.health,
                    it.health_pct,
                    esc(&it.trim_status),
                    esc(it.modified.as_deref().unwrap_or("")),
                ));
            }
            s
        }
        _ => {
            let mut s = String::from("STORM RECOVERY Report\n=====================\n\n");
            for it in items {
                s.push_str(&format!(
                    "[{} {}%] {} | {} | {} bytes | {}\n",
                    it.source.as_key(),
                    it.health_pct,
                    it.full_path,
                    it.trim_status,
                    it.size,
                    it.modified.as_deref().unwrap_or("-"),
                ));
            }
            s
        }
    };
    fs::write(dest, content).map_err(|e| format!("Failed to save report: {e}"))
}

pub fn save_session(session: &ScanSessionFile, dest: &Path) -> Result<(), String> {
    let json = serde_json::to_string(session)
        .map_err(|e| format!("Session serialize failed: {e}"))?;
    fs::write(dest, json).map_err(|e| format!("Failed to save session: {e}"))
}

pub fn load_session(src: &Path) -> Result<ScanSessionFile, String> {
    let raw = fs::read_to_string(src).map_err(|e| format!("Failed to read session: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("Invalid session JSON: {e}"))
}
