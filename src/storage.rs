use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Globalization::{GetSystemDefaultUILanguage, GetUserDefaultUILanguage};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

use crate::models::AppSettings;

static IO_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn io_lock() -> &'static Mutex<()> {
    IO_LOCK.get_or_init(|| Mutex::new(()))
}

fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    if parent.join(".portable").exists() {
        Some(parent.join("data"))
    } else {
        None
    }
}

pub fn is_portable_mode() -> bool {
    portable_data_dir().is_some()
}

pub fn app_data_dir() -> PathBuf {
    let dir = if let Some(portable) = portable_data_dir() {
        portable
    } else {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("STORM RECOVERY")
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn webview_data_dir() -> PathBuf {
    let dir = if let Some(portable) = portable_data_dir() {
        portable.join("WebView2")
    } else {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("STORM RECOVERY").join("WebView2"))
            .unwrap_or_else(|| app_data_dir().join("WebView2"))
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn updates_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("STORM_RECOVERY_updates");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn path_to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn normalize_language_code(raw: &str) -> String {
    match raw.trim() {
        "auto" => "auto".to_string(),
        "de" | "en" | "es" | "fr" | "it" | "pt-BR" | "vi" | "be" | "ru" | "uk" | "ur" | "ar"
        | "hi" | "bn" | "ja" | "zh" => raw.trim().to_string(),
        "pt" | "pt-PT" | "pt_BR" => "pt-BR".to_string(),
        "" => "auto".to_string(),
        _ => "en".to_string(),
    }
}

pub fn map_win32_lang_id(lang_id: u16) -> &'static str {
    let primary = lang_id & 0x03FF;
    match primary {
        0x07 => "de",
        0x0A => "es",
        0x0C => "fr",
        0x10 => "it",
        0x16 => "pt-BR",
        0x2A => "vi",
        0x23 => "be",
        0x19 => "ru",
        0x22 => "uk",
        0x20 => "ur",
        0x01 => "ar",
        0x39 => "hi",
        0x45 => "bn",
        0x11 => "ja",
        0x04 => "zh",
        _ => "en",
    }
}

pub fn detect_os_language() -> String {
    let user_lang = unsafe { GetUserDefaultUILanguage() };
    let lang_id = if user_lang != 0 {
        user_lang
    } else {
        unsafe { GetSystemDefaultUILanguage() }
    };
    map_win32_lang_id(lang_id).to_string()
}

pub fn resolve_effective_language(raw: &str) -> String {
    let norm = normalize_language_code(raw);
    if norm == "auto" {
        detect_os_language()
    } else {
        norm
    }
}

fn atomic_replace_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    let src_w = path_to_wide(src);
    let dst_w = path_to_wide(dst);
    for delay in [0u64, 30, 60, 120, 240] {
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
    }
    Err(format!("Failed to replace {} atomically", dst.display()))
}

fn save_json_atomic<T: serde::Serialize>(path: &Path, data: &T) -> Result<(), String> {
    let _guard = io_lock().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = append_suffix(path, ".tmp");
    let bak = append_suffix(path, ".bak");
    let bak2 = append_suffix(path, ".bak2");
    let bytes = serde_json::to_vec_pretty(data)
        .map_err(|e| format!("Serialize error: {e}"))?;

    {
        let mut f = File::create(&tmp).map_err(|e| format!("Temp create error: {e}"))?;
        f.write_all(&bytes).map_err(|e| format!("Temp write error: {e}"))?;
        f.sync_all().map_err(|e| format!("Temp fsync error: {e}"))?;
    }

    if path.exists() {
        if bak.exists() {
            let _ = fs::copy(&bak, &bak2);
        }
        let _ = fs::copy(path, &bak);
    }

    atomic_replace_with_retry(&tmp, path)
}

fn quarantine_corrupt(path: &Path) {
    if !path.exists() {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let q = append_suffix(path, &format!(".corrupt_{ts}"));
    let _ = fs::rename(path, q);
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    let candidates = [
        path.clone(),
        append_suffix(&path, ".bak"),
        append_suffix(&path, ".bak2"),
    ];
    for (idx, cand) in candidates.iter().enumerate() {
        if let Ok(raw) = fs::read_to_string(cand) {
            if let Ok(mut s) = serde_json::from_str::<AppSettings>(&raw) {
                s.language = normalize_language_code(&s.language);
                if s.font.trim().is_empty() {
                    s.font = "Century Gothic".to_string();
                }
                if s.theme.trim().is_empty() {
                    s.theme = "midnight".to_string();
                }
                if idx > 0 {
                    let _ = save_json_atomic(&path, &s);
                }
                return s;
            } else if idx == 0 {
                quarantine_corrupt(cand);
            }
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    save_json_atomic(&settings_path(), settings)
}

pub fn export_settings_backup(dest: &Path, settings: &AppSettings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Backup serialize failed: {e}"))?;
    fs::write(dest, json).map_err(|e| format!("Backup write failed: {e}"))
}

pub fn import_settings_backup(src: &Path) -> Result<AppSettings, String> {
    let raw = fs::read_to_string(src).map_err(|e| format!("Backup read failed: {e}"))?;
    let mut s: AppSettings = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid backup JSON: {e}"))?;
    s.language = normalize_language_code(&s.language);
    save_settings(&s)?;
    Ok(s)
}
