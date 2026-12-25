use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::{
    categorize_extension, extract_extension, make_item_id, unix_to_iso, HealthStatus,
    RecoveredItem, RecoverySource,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShieldEntry {
    pub id: String,
    pub original_path: String,
    pub vault_path: String,
    pub name: String,
    pub drive_id: String,
    pub size: u64,
    pub backed_up_at: String,
    pub deleted_detected: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ShieldManifest {
    entries: Vec<ShieldEntry>,
}

pub fn shield_vault_dir() -> PathBuf {
    let dir = crate::storage::app_data_dir().join("shield_vault");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn manifest_path() -> PathBuf {
    shield_vault_dir().join("manifest.json")
}

fn load_manifest() -> ShieldManifest {
    let p = manifest_path();
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_manifest(m: &ShieldManifest) {
    if let Ok(json) = serde_json::to_string_pretty(m) {
        let _ = fs::write(manifest_path(), json);
    }
}

pub fn list_shield_entries() -> Vec<ShieldEntry> {
    let mut m = load_manifest();
    let mut dirty = false;
    for e in &mut m.entries {
        let exists = Path::new(&e.original_path).exists();
        if !exists && !e.deleted_detected {
            e.deleted_detected = true;
            dirty = true;
        }
    }
    if dirty {
        save_manifest(&m);
    }
    m.entries
}

pub fn list_shield_items_for_drive(drive_letter: &str) -> Vec<RecoveredItem> {
    let clean = format!("{}:", drive_letter.trim_end_matches('\\').trim_end_matches(':')).to_ascii_uppercase();
    list_shield_entries()
        .into_iter()
        .filter(|e| e.drive_id.eq_ignore_ascii_case(&clean) && e.deleted_detected && Path::new(&e.vault_path).exists())
        .map(|e| {
            let ext = extract_extension(&e.name);
            let parent = Path::new(&e.original_path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            RecoveredItem {
                id: make_item_id(RecoverySource::ShieldVault, &clean, &e.vault_path),
                name: e.name,
                full_path: e.original_path,
                parent_path: parent,
                ext: ext.clone(),
                category: categorize_extension(&ext).to_string(),
                size: e.size,
                is_dir: false,
                created: None,
                modified: Some(e.backed_up_at.clone()),
                deleted_at: Some(e.backed_up_at),
                source: RecoverySource::ShieldVault,
                health: HealthStatus::Excellent,
                health_pct: 100,
                trim_status: "immune_shield".to_string(),
                resident: false,
                mft_record: None,
                data_runs: Vec::new(),
                cluster_size: 4096,
                source_drive: clean.clone(),
                physical_offset: None,
                vss_path: None,
                real_source_path: Some(e.vault_path),
                resident_bytes_b64: None,
                compressed: false,
                notes: "100% intact copy protected by TRIM-Proof Deletion Shield".to_string(),
            }
        })
        .collect()
}

pub fn vault_usage_bytes() -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(shield_vault_dir()) {
        for ent in rd.flatten() {
            if let Ok(m) = ent.metadata() {
                if m.is_file() {
                    total = total.saturating_add(m.len());
                }
            }
        }
    }
    total
}

/// Performs one incremental mirror pass for all user-configured shield folders.
/// Respects max_mb and retention_days quotas cleanly.
pub fn sync_shield_folders(folders: &[String], max_mb: u64, retention_days: u32) -> usize {
    if folders.is_empty() {
        return 0;
    }
    let vault = shield_vault_dir();
    let max_bytes = max_mb.max(32).saturating_mul(1024 * 1024);
    let mut manifest = load_manifest();
    let mut by_orig: HashMap<String, usize> = manifest
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.original_path.to_ascii_lowercase(), i))
        .collect();
    let mut copied = 0usize;
    let mut used = vault_usage_bytes();

    for folder in folders {
        let root = Path::new(folder);
        if !root.is_dir() {
            continue;
        }
        snapshot_dir(root, &vault, max_bytes, &mut used, &mut manifest, &mut by_orig, &mut copied, 0);
    }

    // Mark missing originals as deleted_detected
    let now_secs = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let retention_secs = (retention_days.max(1) as i64) * 86_400;
    manifest.entries.retain(|e| {
        if !Path::new(&e.vault_path).exists() {
            return false;
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&e.backed_up_at) {
            if now_secs - dt.timestamp() > retention_secs && !Path::new(&e.original_path).exists() {
                let _ = fs::remove_file(&e.vault_path);
                return false;
            }
        }
        true
    });
    for e in &mut manifest.entries {
        if !Path::new(&e.original_path).exists() {
            e.deleted_detected = true;
        }
    }
    save_manifest(&manifest);
    copied
}

#[allow(clippy::too_many_arguments)]
fn snapshot_dir(
    dir: &Path,
    vault: &Path,
    max_bytes: u64,
    used: &mut u64,
    manifest: &mut ShieldManifest,
    by_orig: &mut HashMap<String, usize>,
    copied: &mut usize,
    depth: usize,
) {
    if depth > 4 || *used >= max_bytes {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        if *used >= max_bytes {
            break;
        }
        let path = ent.path();
        let Ok(meta) = ent.metadata() else {
            continue;
        };
        if meta.is_dir() {
            snapshot_dir(&path, vault, max_bytes, used, manifest, by_orig, copied, depth + 1);
            continue;
        }
        let sz = meta.len();
        if sz == 0 || sz > 32 * 1024 * 1024 || *used + sz > max_bytes {
            continue;
        }
        let orig_str = path.to_string_lossy().to_string();
        let key = orig_str.to_ascii_lowercase();
        if let Some(&idx) = by_orig.get(&key) {
            if manifest.entries[idx].size == sz && Path::new(&manifest.entries[idx].vault_path).exists() {
                continue;
            }
        }
        let id = make_item_id(RecoverySource::ShieldVault, "SHIELD", &orig_str);
        let name = ent.file_name().to_string_lossy().to_string();
        let dest = vault.join(format!("{id}_{name}"));
        if fs::copy(&path, &dest).is_ok() {
            *used = used.saturating_add(sz);
            let drv = orig_str.chars().next().map(|c| format!("{}:", c.to_ascii_uppercase())).unwrap_or_default();
            let now_iso = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| unix_to_iso(d.as_secs() as i64))
                .unwrap_or_default();
            let entry = ShieldEntry {
                id,
                original_path: orig_str,
                vault_path: dest.to_string_lossy().to_string(),
                name,
                drive_id: drv,
                size: sz,
                backed_up_at: now_iso,
                deleted_detected: false,
            };
            if let Some(&idx) = by_orig.get(&key) {
                manifest.entries[idx] = entry;
            } else {
                by_orig.insert(key, manifest.entries.len());
                manifest.entries.push(entry);
            }
            *copied += 1;
        }
    }
}

pub fn clear_shield_vault() -> u64 {
    let mut removed = 0u64;
    if let Ok(rd) = fs::read_dir(shield_vault_dir()) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file() {
                if let Ok(m) = p.metadata() {
                    removed = removed.saturating_add(m.len());
                }
                let _ = fs::remove_file(p);
            }
        }
    }
    save_manifest(&ShieldManifest::default());
    removed
}
