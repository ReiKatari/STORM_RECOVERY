use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use chrono::Utc;
use serde_json::Value;

use crate::models::UpdateInfo;

const SGW_LATEST_URL: &str =
    "https://stormgamesworld.ru/api/programs/releases?repo=STORM_RECOVERY&latest=1";
const GITHUB_LATEST_URL: &str =
    "https://api.github.com/repos/ReiKatari/STORM_RECOVERY/releases/latest";

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn normalize_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let cleaned = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let core = cleaned.split(['-', '+', ' ']).next().unwrap_or(cleaned).trim();
    let mut parts = core.split('.').filter(|s| !s.is_empty());
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer_version(remote: &str, current: &str) -> bool {
    let Some(r) = normalize_semver(remote) else { return false };
    let Some(c) = normalize_semver(current) else { return false };
    r > c
}

fn find_setup_asset(assets: &[Value]) -> (String, String, u64) {
    let mut fallback = (String::new(), String::new(), 0u64);
    for a in assets {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = a
            .get("browser_download_url")
            .or_else(|| a.get("download_url"))
            .or_else(|| a.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let size = a
            .get("size")
            .or_else(|| a.get("sizeBytes"))
            .or_else(|| a.get("size_bytes"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if url.is_empty() || name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("_setup.exe") || lower.ends_with("setup.exe") {
            return (name, url, size);
        }
        if fallback.0.is_empty() && lower.ends_with(".exe") {
            fallback = (name, url, size);
        }
    }
    fallback
}

fn parse_release_json(json: &Value, source: &str) -> Option<UpdateInfo> {
    let rel = json.get("release").unwrap_or(json);
    let tag = rel
        .get("tag_name")
        .or_else(|| rel.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .to_string();
    if tag.is_empty() {
        return None;
    }
    let current = current_version().to_string();
    let has_update = is_newer_version(&tag, &current);
    let title = rel
        .get("name")
        .or_else(|| rel.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or(&format!("STORM RECOVERY {tag}"))
        .to_string();
    let notes = rel
        .get("body")
        .or_else(|| rel.get("notes"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let published_at = rel
        .get("published_at")
        .or_else(|| rel.get("createdAt"))
        .or_else(|| rel.get("created_at"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let default_url = if source == "github" {
        format!("https://github.com/ReiKatari/STORM_RECOVERY/releases/tag/{tag}")
    } else {
        "https://stormgamesworld.ru/programs?repo=STORM_RECOVERY".to_string()
    };
    let release_url = rel
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("https://") && !s.contains("0.0.0.0"))
        .map(|s| s.to_string())
        .unwrap_or(default_url);
    let assets = rel
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let (asset_name, download_url, asset_size) = find_setup_asset(assets);

    let (sgw_download_url, sgw_asset_name, sgw_asset_size, sgw_release_url) = if source == "stormgamesworld" {
        (download_url.clone(), asset_name.clone(), asset_size, release_url.clone())
    } else {
        (String::new(), String::new(), 0, String::new())
    };
    let (github_download_url, github_asset_name, github_asset_size, github_release_url) = if source == "github" {
        (download_url.clone(), asset_name.clone(), asset_size, release_url.clone())
    } else {
        (String::new(), String::new(), 0, String::new())
    };

    Some(UpdateInfo {
        current_version: current,
        latest_version: tag,
        has_update,
        title,
        notes,
        download_url,
        source: source.to_string(),
        asset_name,
        checked_at: Utc::now().to_rfc3339(),
        published_at,
        asset_size,
        release_url,
        sgw_download_url,
        sgw_asset_name,
        sgw_asset_size,
        sgw_release_url,
        github_download_url,
        github_asset_name,
        github_asset_size,
        github_release_url,
        error: String::new(),
    })
}

async fn fetch_mirror(client: &reqwest::Client, url: &str, source: &str) -> Option<UpdateInfo> {
    let mut req = client
        .get(url)
        .timeout(Duration::from_secs(7))
        .header("User-Agent", format!("STORM-RECOVERY/{}", current_version()));
    if source == "github" {
        req = req.header("Accept", "application/vnd.github+json");
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json = resp.json::<Value>().await.ok()?;
    parse_release_json(&json, source)
}

pub async fn check_for_updates(client: &reqwest::Client) -> UpdateInfo {
    let cur = current_version().to_string();
    let (sgw_opt, gh_opt) = tokio::join!(
        fetch_mirror(client, SGW_LATEST_URL, "stormgamesworld"),
        fetch_mirror(client, GITHUB_LATEST_URL, "github")
    );

    let mut chosen = match (sgw_opt.as_ref(), gh_opt.as_ref()) {
        (Some(s), Some(g)) => {
            let sv = normalize_semver(&s.latest_version).unwrap_or((0, 0, 0));
            let gv = normalize_semver(&g.latest_version).unwrap_or((0, 0, 0));
            if gv > sv { g.clone() } else { s.clone() }
        }
        (Some(s), None) => s.clone(),
        (None, Some(g)) => g.clone(),
        (None, None) => {
            return UpdateInfo {
                current_version: cur.clone(),
                latest_version: cur,
                has_update: false,
                title: String::new(),
                notes: String::new(),
                download_url: String::new(),
                source: "error".to_string(),
                asset_name: String::new(),
                checked_at: Utc::now().to_rfc3339(),
                published_at: String::new(),
                asset_size: 0,
                release_url: String::new(),
                sgw_download_url: String::new(),
                sgw_asset_name: String::new(),
                sgw_asset_size: 0,
                sgw_release_url: String::new(),
                github_download_url: String::new(),
                github_asset_name: String::new(),
                github_asset_size: 0,
                github_release_url: String::new(),
                error: "ERR:update_error_default".to_string(),
            };
        }
    };

    let target_ver = normalize_semver(&chosen.latest_version);
    if let Some(s) = sgw_opt {
        if normalize_semver(&s.latest_version) == target_ver {
            chosen.sgw_download_url = s.download_url;
            chosen.sgw_asset_name = s.asset_name;
            chosen.sgw_asset_size = s.asset_size;
            chosen.sgw_release_url = s.release_url;
            if chosen.published_at.is_empty() {
                chosen.published_at = s.published_at;
            }
        }
    }
    if let Some(g) = gh_opt {
        if normalize_semver(&g.latest_version) == target_ver {
            chosen.github_download_url = g.download_url;
            chosen.github_asset_name = g.asset_name;
            chosen.github_asset_size = g.asset_size;
            chosen.github_release_url = g.release_url;
            if chosen.published_at.is_empty() {
                chosen.published_at = g.published_at;
            }
        }
    }
    chosen
}

pub fn is_allowed_download_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url.trim()) else { return false };
    if parsed.scheme() != "https" { return false; }
    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else { return false };
    matches!(
        host.as_str(),
        "stormgamesworld.ru"
            | "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
    )
}

pub fn extract_expected_sha256(notes: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.to_ascii_lowercase();
    for line in notes.lines() {
        if !target.is_empty() && !line.to_ascii_lowercase().contains(&target) {
            continue;
        }
        for tok in line.split(|c: char| !c.is_ascii_hexdigit()) {
            if tok.len() == 64 {
                return Some(tok.to_ascii_lowercase());
            }
        }
    }
    None
}

fn verify_authenticode(path: &std::path::Path) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
        WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: std::ptr::null_mut(),
        pSIPClientData: std::ptr::null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file_info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: std::ptr::null_mut(),
        pwszURLReference: std::ptr::null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: std::ptr::null_mut(),
    };
    let status = unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut trust_data as *mut _ as *mut _) };
    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { let _ = WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut trust_data as *mut _ as *mut _); }
    status == 0
}

pub async fn download_installer<F>(
    client: &reqwest::Client,
    info: &UpdateInfo,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, u64, u8),
{
    let url = info.download_url.trim();
    if !is_allowed_download_url(url) {
        return Err("Blocked untrusted update download URL".to_string());
    }
    let safe_name: String = if info.asset_name.trim().is_empty() {
        "STORM_RECOVERY_Setup.exe".to_string()
    } else {
        info.asset_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-' | '.'))
            .collect()
    };
    let dest = crate::storage::updates_dir().join(safe_name);
    let mut resp = client
        .get(url)
        .timeout(Duration::from_secs(300))
        .header("User-Agent", format!("STORM-RECOVERY/{}", current_version()))
        .send()
        .await
        .map_err(|e| format!("Download request failed: {e}"))?;
    if !is_allowed_download_url(resp.url().as_str()) {
        return Err("Blocked redirect to untrusted update host".to_string());
    }
    if !resp.status().is_success() {
        return Err(format!("Download failed: HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(info.asset_size);
    let mut file = std::fs::File::create(&dest).map_err(|e| format!("File create failed: {e}"))?;
    let mut downloaded = 0u64;
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("Stream read failed: {e}"))? {
        file.write_all(&chunk).map_err(|e| format!("Disk write failed: {e}"))?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        let pct = if total > 0 { ((downloaded * 100) / total).min(100) as u8 } else { 50 };
        on_progress(downloaded, total, pct);
    }
    let _ = file.sync_all();
    drop(file);

    let got_sha: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if let Some(exp) = extract_expected_sha256(&info.notes, &info.asset_name) {
        if got_sha != exp {
            let _ = std::fs::remove_file(&dest);
            return Err("SHA-256 verification failed for downloaded installer".to_string());
        }
    }
    if !verify_authenticode(&dest) {
        let _ = std::fs::remove_file(&dest);
        return Err("Authenticode signature check failed for downloaded installer".to_string());
    }
    Ok(dest)
}
