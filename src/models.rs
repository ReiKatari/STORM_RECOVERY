use serde::{Deserialize, Serialize};

use crate::engine::{CustomSignature, DriveInfo, ScanProgress, ScanStats, VssSnapshotInfo};
use crate::engine::shield::ShieldEntry;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: String,
    pub accent: String,
    pub font: String,
    pub scale: String,
    pub language: String,
    pub close_to_tray: bool,
    pub auto_check_updates: bool,
    pub skipped_update_version: Option<String>,
    pub sidebar_collapsed: bool,
    pub settings_modal_w: Option<u32>,
    pub settings_modal_h: Option<u32>,
    // STORM RECOVERY domain settings
    pub worker_threads: u32,
    pub fast_skip_trim_zeros: bool,
    pub show_trim_zeroed: bool,
    pub preserve_structure: bool,
    pub same_drive_guard: bool,
    pub auto_pause_trim_on_scan: bool,
    pub max_carve_mb: u64,
    pub default_recovery_dir: String,
    pub custom_signatures: Vec<CustomSignature>,
    pub shield_enabled: bool,
    pub shield_folders: Vec<String>,
    pub shield_max_mb: u64,
    pub shield_retention_days: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "midnight".to_string(),
            accent: "#8B5CF6".to_string(),
            font: "Century Gothic".to_string(),
            scale: "auto".to_string(),
            language: "auto".to_string(),
            close_to_tray: true,
            auto_check_updates: true,
            skipped_update_version: None,
            sidebar_collapsed: false,
            settings_modal_w: None,
            settings_modal_h: None,
            worker_threads: 4,
            fast_skip_trim_zeros: true,
            show_trim_zeroed: true,
            preserve_structure: true,
            same_drive_guard: true,
            auto_pause_trim_on_scan: false,
            max_carve_mb: 2048,
            default_recovery_dir: String::new(),
            custom_signatures: Vec::new(),
            shield_enabled: false,
            shield_folders: Vec::new(),
            shield_max_mb: 512,
            shield_retention_days: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub title: String,
    pub notes: String,
    pub download_url: String,
    pub source: String,
    pub asset_name: String,
    pub checked_at: String,
    pub published_at: String,
    pub asset_size: u64,
    pub release_url: String,
    pub sgw_download_url: String,
    pub sgw_asset_name: String,
    pub sgw_asset_size: u64,
    pub sgw_release_url: String,
    pub github_download_url: String,
    pub github_asset_name: String,
    pub github_asset_size: u64,
    pub github_release_url: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppStatePayload {
    pub version: String,
    pub is_portable: bool,
    pub is_elevated: bool,
    pub os_language: String,
    pub effective_language: String,
    pub data_dir: String,
    pub settings: AppSettings,
    pub drives: Vec<DriveInfo>,
    pub vss_snapshots: Vec<VssSnapshotInfo>,
    pub shield_entries: Vec<ShieldEntry>,
    pub shield_vault_bytes: u64,
    pub is_scanning: bool,
    pub is_paused: bool,
    pub progress: Option<ScanProgress>,
    pub stats: ScanStats,
    pub catalog_count: usize,
    pub ram_mb: u64,
    pub thread_count: u32,
    pub app_icon_data_uri: String,
}

#[derive(Debug)]
pub enum UserEvent {
    UiReady,
    PushState(Box<AppStatePayload>),
    Toast { kind: String, text: String },
    EvalJs(String),
    ScanProgress(ScanProgress),
    ScanFinished(ScanProgress),
    TrayShow,
    TrayAbout,
    TrayQuit,
    TrayRefresh,
    UpdateChecked(Box<UpdateInfo>, bool),
    UpdateProgress(u64, u64, u8),
}

/// Theme window background RGBA matching STORM LIMITS canonical 9 themes.
pub fn theme_bg_rgba(theme: &str) -> (u8, u8, u8, u8) {
    match theme.trim().to_ascii_lowercase().as_str() {
        "night" => (4, 5, 8, 255),
        "dark" => (17, 19, 24, 255),
        "day" => (244, 246, 251, 255),
        "fantasy" => (14, 19, 36, 255),
        "cyberpunk" => (11, 10, 16, 255),
        "warhammer" | "warhammer 40k" => (12, 10, 8, 255),
        "elemental" => (9, 19, 24, 255),
        "storm" => (7, 11, 26, 255),
        _ => (13, 11, 24, 255), // midnight
    }
}

#[derive(Clone, Copy)]
pub struct TrayThemeColors {
    pub bg: u32,
    pub border: u32,
    pub hover: u32,
    pub text: u32,
    pub muted: u32,
}

pub fn parse_hex_colorref(hex: &str, fallback: u32) -> u32 {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return fallback;
    }
    let Ok(r) = u8::from_str_radix(&h[0..2], 16) else { return fallback };
    let Ok(g) = u8::from_str_radix(&h[2..4], 16) else { return fallback };
    let Ok(b) = u8::from_str_radix(&h[4..6], 16) else { return fallback };
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub fn theme_tray_colors(theme: &str, accent_hex: &str) -> TrayThemeColors {
    let border = parse_hex_colorref(accent_hex, 0x00F65C8B);
    match theme.trim().to_ascii_lowercase().as_str() {
        "night" => TrayThemeColors { bg: 0x00140D0A, border, hover: 0x003E281E, text: 0x00FAF2EE, muted: 0x00C2A79A },
        "dark" => TrayThemeColors { bg: 0x00221C19, border, hover: 0x003C302B, text: 0x00F6F4F4, muted: 0x00B3A7A1 },
        "day" => TrayThemeColors { bg: 0x00FFFFFF, border, hover: 0x00F5E9E3, text: 0x00271811, muted: 0x0065554B },
        "fantasy" => TrayThemeColors { bg: 0x0030151A, border, hover: 0x005C2935, text: 0x00C3F9FE, muted: 0x00DEB8CB },
        "cyberpunk" => TrayThemeColors { bg: 0x00261015, border, hover: 0x0047182A, text: 0x00FCFAF8, muted: 0x00FCD37D },
        "warhammer" | "warhammer 40k" => TrayThemeColors { bg: 0x00101419, border, hover: 0x00242C38, text: 0x00C7F3FE, muted: 0x008CA9BD },
        "elemental" => TrayThemeColors { bg: 0x00282010, border, hover: 0x0046381B, text: 0x00FDFAEF, muted: 0x00CFC18F },
        "storm" => TrayThemeColors { bg: 0x00361910, border, hover: 0x0062311D, text: 0x00FFF5F1, muted: 0x00E4B49E },
        _ => TrayThemeColors { bg: 0x00261014, border, hover: 0x0052262E, text: 0x00FFFFFF, muted: 0x00D8A9B5 }, // MIDNIGHT
    }
}
