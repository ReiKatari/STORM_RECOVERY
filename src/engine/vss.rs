use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use super::{
    categorize_extension, extract_extension, make_item_id, unix_to_iso, HealthStatus,
    RecoveredItem, RecoverySource, VssSnapshotInfo,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Enumerate Volume Shadow Copies silently in background (zero windows).
pub fn list_vss_snapshots() -> Vec<VssSnapshotInfo> {
    if !super::drive_info::is_elevated() {
        return Vec::new();
    }
    let script = r#"
$ErrorActionPreference='SilentlyContinue'
$vols=@{}
Get-CimInstance Win32_Volume | ForEach-Object { if($_.DeviceID -and $_.DriveLetter){ $vols[$_.DeviceID.ToLower()]=$_.DriveLetter.TrimEnd(':') } }
$items=@(Get-CimInstance Win32_ShadowCopy | ForEach-Object {
  $dl = $vols[$_.VolumeName.ToLower()]
  if(-not $dl){ $dl = '' }
  [PSCustomObject]@{
    id = [string]$_.ID
    device_object = [string]$_.DeviceObject
    volume_name = [string]$_.VolumeName
    drive_letter = [string]$dl
    created_at = if($_.InstallDate){ $_.InstallDate.ToUniversalTime().ToString('o') } else { '' }
    provider_name = [string]$_.ProviderID
  }
})
$items | ConvertTo-Json -Compress
"#;
    let Ok(out) = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() || raw == "null" {
        return Vec::new();
    }
    let parsed: Result<Value, _> = serde_json::from_str(&raw);
    let Ok(val) = parsed else {
        return Vec::new();
    };
    let arr = match val {
        Value::Array(a) => a,
        obj @ Value::Object(_) => vec![obj],
        _ => return Vec::new(),
    };
    arr.into_iter()
        .filter_map(|v| {
            let dev = v.get("device_object")?.as_str()?.to_string();
            if dev.is_empty() {
                return None;
            }
            Some(VssSnapshotInfo {
                id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                device_object: dev,
                volume_name: v.get("volume_name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                drive_letter: v.get("drive_letter").and_then(|x| x.as_str()).unwrap_or("").to_ascii_uppercase(),
                created_at: v.get("created_at").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                provider_name: v.get("provider_name").and_then(|x| x.as_str()).unwrap_or("Microsoft VSS").to_string(),
            })
        })
        .collect()
}

/// Create a new ClientAccessible Volume Shadow Copy on the given drive (e.g. "C:").
pub fn create_vss_snapshot(drive_letter: &str) -> Result<VssSnapshotInfo, String> {
    if !super::drive_info::is_elevated() {
        return Err("Administrator privileges are required to create a VSS shadow copy.".to_string());
    }
    let clean = drive_letter.trim_end_matches('\\').trim_end_matches(':').to_ascii_uppercase();
    if clean.len() != 1 || !clean.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(format!("Invalid drive letter: {drive_letter}"));
    }
    let script = format!(
        r#"$ErrorActionPreference='Stop'; $r = (Get-WmiObject -List Win32_ShadowCopy).Create('{clean}:\', 'ClientAccessible'); if($r.ReturnValue -ne 0){{ throw "VSS Create failed with code $($r.ReturnValue)" }}; $s = Get-CimInstance Win32_ShadowCopy | Where-Object {{ $_.ID -eq $r.ShadowID }}; [PSCustomObject]@{{ id=[string]$s.ID; device_object=[string]$s.DeviceObject; volume_name=[string]$s.VolumeName; drive_letter='{clean}'; created_at=if($s.InstallDate){{$s.InstallDate.ToUniversalTime().ToString('o')}}else{{''}}; provider_name=[string]$s.ProviderID }} | ConvertTo-Json -Compress"#
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke VSS creation: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "VSS shadow copy creation failed".to_string()
        } else {
            err
        });
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    serde_json::from_str::<VssSnapshotInfo>(&raw)
        .map_err(|e| format!("Failed to parse created VSS info: {e}"))
}

/// Walk a VSS shadow copy and return files/folders missing on the live drive (100% TRIM-immune).
pub fn scan_vss_deleted(
    drive_letter: &str,
    snapshot: &VssSnapshotInfo,
    target_subdir: Option<&str>,
    max_items: usize,
    cancel: &AtomicBool,
) -> Vec<RecoveredItem> {
    let mut results = Vec::new();
    let clean = drive_letter.trim_end_matches('\\').trim_end_matches(':').to_ascii_uppercase();
    let dev = snapshot.device_object.trim_end_matches('\\');
    if dev.is_empty() {
        return results;
    }

    // Build candidate root paths: prioritize user-specified folder, else common high-value folders
    let roots: Vec<String> = if let Some(sub) = target_subdir.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let rel = sub
            .trim_start_matches(&format!(r"{clean}:\"))
            .trim_start_matches(&format!(r"{clean}:"))
            .trim_start_matches('\\');
        vec![rel.to_string()]
    } else {
        vec![
            "Users".to_string(),
            "Documents".to_string(),
            "Downloads".to_string(),
            "Desktop".to_string(),
            "Projects".to_string(),
        ]
    };

    for rel_root in roots {
        if cancel.load(Ordering::Relaxed) || results.len() >= max_items {
            break;
        }
        let vss_start = format!(r"{dev}\{rel_root}");
        let live_start = format!(r"{clean}:\{rel_root}");
        if Path::new(&vss_start).exists() {
            walk_compare_vss(
                Path::new(&vss_start),
                Path::new(&live_start),
                &format!("{clean}:"),
                &snapshot.created_at,
                0,
                max_items,
                cancel,
                &mut results,
            );
        }
    }
    results
}

#[allow(clippy::too_many_arguments)]
fn walk_compare_vss(
    vss_dir: &Path,
    live_dir: &Path,
    drive_id: &str,
    snap_date: &str,
    depth: usize,
    max_items: usize,
    cancel: &AtomicBool,
    out: &mut Vec<RecoveredItem>,
) {
    if depth > 8 || out.len() >= max_items || cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(rd) = fs::read_dir(vss_dir) else {
        return;
    };
    for ent in rd.flatten() {
        if out.len() >= max_items || cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "appdata" | "node_modules" | "cache" | "code cache" | "gpucache" | ".git" | "windows" | "winsxs"
        ) && depth >= 1
        {
            continue;
        }
        let v_path = ent.path();
        let l_path = live_dir.join(&name);
        let Ok(v_meta) = ent.metadata() else {
            continue;
        };
        let is_dir = v_meta.is_dir();
        let live_exists = l_path.exists();

        if !live_exists {
            let full = l_path.to_string_lossy().to_string();
            let parent = live_dir.to_string_lossy().to_string();
            let ext = if is_dir { String::new() } else { extract_extension(&name) };
            let modified = v_meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| unix_to_iso(d.as_secs() as i64));

            out.push(RecoveredItem {
                id: make_item_id(RecoverySource::VssSnapshot, drive_id, &v_path.to_string_lossy()),
                name,
                full_path: full,
                parent_path: parent,
                ext: ext.clone(),
                category: if is_dir { "folders".to_string() } else { categorize_extension(&ext).to_string() },
                size: if is_dir { 0 } else { v_meta.len() },
                is_dir,
                created: None,
                modified,
                deleted_at: if snap_date.is_empty() { None } else { Some(snap_date.to_string()) },
                source: RecoverySource::VssSnapshot,
                health: HealthStatus::Excellent,
                health_pct: 100,
                trim_status: "immune_vss".to_string(),
                resident: false,
                mft_record: None,
                data_runs: Vec::new(),
                cluster_size: 4096,
                source_drive: drive_id.to_string(),
                physical_offset: None,
                vss_path: Some(v_path.to_string_lossy().to_string()),
                real_source_path: Some(v_path.to_string_lossy().to_string()),
                resident_bytes_b64: None,
                compressed: false,
                notes: "Deleted from live volume, 100% intact inside VSS shadow copy".to_string(),
            });
        }

        if is_dir {
            walk_compare_vss(&v_path, &l_path, drive_id, snap_date, depth + 1, max_items, cancel, out);
        }
    }
}
