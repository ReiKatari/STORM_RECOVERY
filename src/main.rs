#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod embedded_fonts;
mod engine;
mod models;
mod storage;
mod taskbar;
mod tests;
mod tray;
mod updater;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon, Window, WindowBuilder};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
};
use wry::http::{header::CONTENT_TYPE, Response};
use wry::{WebContext, WebViewBuilder};

use crate::engine::{
    drive_info, preview, recover, shield, signatures, vss, CustomSignature, DriveInfo,
    RecoveredItem, ScanMode, ScanOptions, ScanProgress, ScanSessionFile, ScanStats,
    VssSnapshotInfo,
};
use crate::models::{AppSettings, AppStatePayload, UpdateInfo, UserEvent};

const APP_TITLE: &str = "STORM RECOVERY";
const ICON_PNG_BYTES: &[u8] = include_bytes!("../assets/icon_128.png");
const GUIDE_DRIVES_PNG: &[u8] = include_bytes!("../assets/guide/drives.png");
const GUIDE_FILES_PNG: &[u8] = include_bytes!("../assets/guide/files.png");
const GUIDE_SHIELD_PNG: &[u8] = include_bytes!("../assets/guide/shield.png");
const GUIDE_SETTINGS_PNG: &[u8] = include_bytes!("../assets/guide/settings.png");
const UI_INDEX_HTML: &str = include_str!("../ui/index.html");
const UI_STYLES_CSS: &str = include_str!("../ui/styles.css");
const UI_I18N_JS: &str = include_str!("../ui/i18n.js");
const UI_GUIDE_JS: &str = include_str!("../ui/guide.js");
const UI_APP_JS: &str = include_str!("../ui/app.js");

#[repr(C)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[repr(C)]
struct ThreadEntry32 {
    dw_size: u32,
    cnt_usage: u32,
    th32_thread_id: u32,
    th32_owner_process_id: u32,
    tp_base_pri: i32,
    tp_delta_pri: i32,
    dw_flags: u32,
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: HWND,
    h_instance: *mut std::ffi::c_void,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *const std::ffi::c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut std::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn GetCurrentProcessId() -> u32;
    fn K32GetProcessMemoryInfo(
        process: *mut std::ffi::c_void,
        ppsmem_counters: *mut ProcessMemoryCounters,
        cb: u32,
    ) -> i32;
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut std::ffi::c_void;
    fn Thread32First(h_snapshot: *mut std::ffi::c_void, lpte: *mut ThreadEntry32) -> i32;
    fn Thread32Next(h_snapshot: *mut std::ffi::c_void, lpte: *mut ThreadEntry32) -> i32;
    fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetSaveFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
}

fn process_telemetry() -> (u64, u32) {
    let ram_mb = unsafe {
        let mut pmc: ProcessMemoryCounters = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) != 0 {
            ((pmc.working_set_size as u64) + 524_288) / 1_048_576
        } else {
            0
        }
    };
    let thread_count = unsafe {
        const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
        let pid = GetCurrentProcessId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap.is_null() || snap as isize == -1 {
            0
        } else {
            let mut count = 0u32;
            let mut te: ThreadEntry32 = std::mem::zeroed();
            te.dw_size = std::mem::size_of::<ThreadEntry32>() as u32;
            if Thread32First(snap, &mut te) != 0 {
                loop {
                    if te.th32_owner_process_id == pid {
                        count += 1;
                    }
                    if Thread32Next(snap, &mut te) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
            count
        }
    };
    (ram_mb, thread_count)
}

fn pick_file_dialog(save: bool, filter: &str, def_ext: &str, default_name: &str) -> Option<PathBuf> {
    let mut filter_w: Vec<u16> = filter.encode_utf16().collect();
    let ext_w: Vec<u16> = format!("{def_ext}\0").encode_utf16().collect();
    let mut file_buf = vec![0u16; 1024];
    if save {
        for (i, ch) in default_name.encode_utf16().take(file_buf.len() - 1).enumerate() {
            file_buf[i] = ch;
        }
    }
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;

    let mut ofn: OpenFileNameW = unsafe { std::mem::zeroed() };
    ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
    ofn.lpstr_filter = filter_w.as_mut_ptr();
    ofn.n_filter_index = 1;
    ofn.lpstr_file = file_buf.as_mut_ptr();
    ofn.n_max_file = file_buf.len() as u32;
    ofn.lpstr_def_ext = ext_w.as_ptr();
    ofn.flags = if save {
        OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST
    } else {
        OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST
    };

    let ok = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } };
    if ok == 0 {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let s = String::from_utf16_lossy(&file_buf[..len]);
    if s.trim().is_empty() { None } else { Some(PathBuf::from(s)) }
}

/// Hidden native Windows folder picker via PowerShell FolderBrowserDialog (no focus-stealing console).
fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let esc_title = title.replace('\'', "''");
    let script = format!(
        r#"Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = '{esc_title}'; $d.ShowNewFolderButton = $true; if($d.ShowDialog() -eq 'OK'){{ Write-Output $d.SelectedPath }}"#
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Sta", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() { None } else { Some(PathBuf::from(path)) }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

unsafe extern "system" fn enum_find_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if len > 0 {
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title.starts_with(APP_TITLE) {
            let out = lparam as *mut HWND;
            *out = hwnd;
            return 0;
        }
    }
    1
}

fn activate_existing_instance() -> bool {
    let name = to_wide("Local\\STORM_RECOVERY_SINGLE_INSTANCE_V1");
    unsafe {
        let _handle = CreateMutexW(ptr::null(), 1, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let mut found: HWND = ptr::null_mut();
            EnumWindows(Some(enum_find_window), &mut found as *mut _ as LPARAM);
            if !found.is_null() {
                if IsIconic(found) != 0 {
                    ShowWindow(found, SW_RESTORE);
                } else {
                    ShowWindow(found, SW_SHOW);
                }
                SetForegroundWindow(found);
            }
            return true;
        }
    }
    false
}

fn load_window_icon() -> Option<Icon> {
    let img = image::load_from_memory(ICON_PNG_BYTES).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

fn js_escape(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

struct BackendState {
    settings: AppSettings,
    drives: Vec<DriveInfo>,
    mounted_images: Vec<DriveInfo>,
    vss_snapshots: Vec<VssSnapshotInfo>,
    results: Vec<RecoveredItem>,
    last_scan_drive_path: String,
    last_scan_is_image: bool,
    last_progress: Option<ScanProgress>,
    last_stats: ScanStats,
    is_scanning: bool,
    is_paused: bool,
    scan_cancel: Arc<AtomicBool>,
    scan_pause: Arc<AtomicBool>,
    last_update_info: Option<UpdateInfo>,
    app_icon_data_uri: String,
    catalog_count: usize,
}

#[derive(Clone)]
struct AppController {
    state: Arc<Mutex<BackendState>>,
    http: reqwest::Client,
    rt: Arc<tokio::runtime::Runtime>,
    proxy: EventLoopProxy<UserEvent>,
}

#[derive(Debug, Deserialize)]
struct IpcMessage {
    cmd: String,
    #[serde(default)]
    payload: Value,
}

impl AppController {
    fn build_state_payload(&self) -> AppStatePayload {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut all_drives = st.drives.clone();
        all_drives.extend(st.mounted_images.clone());
        let os_lang = storage::detect_os_language();
        let eff_lang = storage::resolve_effective_language(&st.settings.language);
        let (ram_mb, thread_count) = process_telemetry();
        AppStatePayload {
            version: updater::current_version().to_string(),
            is_portable: storage::is_portable_mode(),
            is_elevated: drive_info::is_elevated(),
            os_language: os_lang,
            effective_language: eff_lang,
            data_dir: storage::app_data_dir().to_string_lossy().to_string(),
            settings: st.settings.clone(),
            drives: all_drives,
            vss_snapshots: st.vss_snapshots.clone(),
            shield_entries: shield::list_shield_entries(),
            shield_vault_bytes: shield::vault_usage_bytes(),
            is_scanning: st.is_scanning,
            is_paused: st.is_paused,
            progress: st.last_progress.clone(),
            stats: st.last_stats.clone(),
            catalog_count: st.catalog_count,
            ram_mb,
            thread_count,
            app_icon_data_uri: st.app_icon_data_uri.clone(),
        }
    }

    fn push_state(&self) {
        let payload = self.build_state_payload();
        let _ = self.proxy.send_event(UserEvent::PushState(Box::new(payload)));
    }

    fn toast(&self, kind: &str, text: &str) {
        let _ = self.proxy.send_event(UserEvent::Toast {
            kind: kind.to_string(),
            text: text.to_string(),
        });
    }

    fn eval_js(&self, js: String) {
        let _ = self.proxy.send_event(UserEvent::EvalJs(js));
    }

    fn refresh_drives_async(&self) {
        let ctrl = self.clone();
        std::thread::spawn(move || {
            let drives = drive_info::enumerate_drives();
            let snaps = vss::list_vss_snapshots();
            {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                st.drives = drives;
                st.vss_snapshots = snaps;
            }
            ctrl.push_state();
        });
    }

    fn check_updates_async(&self, manual: bool) {
        let ctrl = self.clone();
        let http = self.http.clone();
        self.rt.spawn(async move {
            let info = updater::check_for_updates(&http).await;
            if info.error.is_empty() {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                st.last_update_info = Some(info.clone());
            }
            let _ = ctrl.proxy.send_event(UserEvent::UpdateChecked(Box::new(info), manual));
        });
    }

    fn query_results_json(&self, params: &Value) -> Value {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let search = params.get("search").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        let category = params.get("category").and_then(|v| v.as_str()).unwrap_or("all").to_ascii_lowercase();
        let source = params.get("source").and_then(|v| v.as_str()).unwrap_or("all").to_ascii_lowercase();
        let health = params.get("health").and_then(|v| v.as_str()).unwrap_or("all").to_ascii_lowercase();
        let sort_by = params.get("sort_by").and_then(|v| v.as_str()).unwrap_or("health");
        let sort_dir = params.get("sort_dir").and_then(|v| v.as_str()).unwrap_or("desc");
        let page = params.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let page_size = params.get("page_size").and_then(|v| v.as_u64()).unwrap_or(200).clamp(20, 1000) as usize;
        let show_trim_zeroed = params.get("show_trim_zeroed").and_then(|v| v.as_bool()).unwrap_or(st.settings.show_trim_zeroed);

        let mut filtered: Vec<&RecoveredItem> = st
            .results
            .iter()
            .filter(|it| {
                if !show_trim_zeroed && matches!(it.health, engine::HealthStatus::TrimZeroed) {
                    return false;
                }
                if category != "all" && it.category.to_ascii_lowercase() != category {
                    return false;
                }
                if source != "all" && it.source.as_key() != source {
                    return false;
                }
                if health != "all" {
                    let hk = format!("{:?}", it.health).to_ascii_lowercase();
                    if hk != health.replace('_', "") {
                        return false;
                    }
                }
                if !search.is_empty() {
                    let hay = format!("{} {} {}", it.name, it.full_path, it.ext).to_ascii_lowercase();
                    if !hay.contains(&search) {
                        return false;
                    }
                }
                true
            })
            .collect();

        filtered.sort_by(|a, b| {
            let ord = match sort_by {
                "name" => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                "size" => a.size.cmp(&b.size),
                "ext" => a.ext.cmp(&b.ext),
                "date" => a.modified.cmp(&b.modified),
                "source" => a.source.as_key().cmp(b.source.as_key()),
                _ => a.health_pct.cmp(&b.health_pct).then_with(|| b.source.is_trim_immune().cmp(&a.source.is_trim_immune())),
            };
            if sort_dir == "asc" { ord } else { ord.reverse() }
        });

        let total = filtered.len();
        let start = (page * page_size).min(total);
        let end = (start + page_size).min(total);
        let rows: Vec<RecoveredItem> = filtered[start..end].iter().map(|i| i.to_summary()).collect();

        json!({
            "total": total,
            "page": page,
            "page_size": page_size,
            "items": rows,
            "stats": st.last_stats,
        })
    }

    fn start_scan(&self, payload: &Value) {
        let drive_id = payload.get("drive_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mode_str = payload.get("mode").and_then(|v| v.as_str()).unwrap_or("trim_rescue");
        let mode = match mode_str {
            "quick" => ScanMode::Quick,
            "deep" => ScanMode::Deep,
            _ => ScanMode::TrimRescue,
        };

        let (drive_opt, settings, cancel, pause) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.is_scanning {
                return;
            }
            let d = st
                .drives
                .iter()
                .chain(st.mounted_images.iter())
                .find(|x| x.id == drive_id)
                .cloned()
                .or_else(|| st.drives.first().cloned());
            if d.is_some() {
                st.is_scanning = true;
                st.is_paused = false;
                st.scan_cancel.store(false, Ordering::Relaxed);
                st.scan_pause.store(false, Ordering::Relaxed);
                st.results.clear();
                st.last_stats = ScanStats::default();
                if let Some(ref di) = d {
                    st.last_scan_drive_path = di.raw_path.clone();
                    st.last_scan_is_image = di.is_image_file;
                }
            }
            (d, st.settings.clone(), st.scan_cancel.clone(), st.scan_pause.clone())
        };

        let Some(drv) = drive_opt else {
            self.toast("error", "No drive selected for scanning");
            return;
        };

        let opts = ScanOptions {
            drive_id: drv.id.clone(),
            raw_path: drv.raw_path.clone(),
            drive_letter: drv.letter.clone(),
            file_system: drv.file_system.clone(),
            is_image_file: drv.is_image_file,
            mode,
            target_subdir: payload.get("target_subdir").and_then(|v| v.as_str()).map(|s| s.to_string()).filter(|s| !s.trim().is_empty()),
            enable_recycle_bin: payload.get("enable_recycle_bin").and_then(|v| v.as_bool()).unwrap_or(true),
            enable_vss: payload.get("enable_vss").and_then(|v| v.as_bool()).unwrap_or(true),
            enable_mft_raw: payload.get("enable_mft_raw").and_then(|v| v.as_bool()).unwrap_or(true),
            enable_journal_i30: payload.get("enable_journal_i30").and_then(|v| v.as_bool()).unwrap_or(true),
            enable_carver: payload.get("enable_carver").and_then(|v| v.as_bool()).unwrap_or(!matches!(mode, ScanMode::Quick)),
            enable_artifacts: payload.get("enable_artifacts").and_then(|v| v.as_bool()).unwrap_or(true),
            fast_skip_trim_zeros: settings.fast_skip_trim_zeros,
            max_carve_mb: payload.get("max_carve_mb").and_then(|v| v.as_u64()).unwrap_or(settings.max_carve_mb),
            worker_threads: settings.worker_threads.max(1) as usize,
            enabled_extensions: payload
                .get("enabled_extensions")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default(),
            custom_signatures: settings.custom_signatures.clone(),
        };

        self.push_state();
        let ctrl = self.clone();
        std::thread::spawn(move || {
            // Optional emergency TRIM guard during scan
            let mut paused_trim = false;
            if settings.auto_pause_trim_on_scan && drv.trim_active && drive_info::is_elevated() {
                if drive_info::set_ntfs_trim_paused(true).is_ok() {
                    paused_trim = true;
                }
            }

            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let (found, final_prog) = engine::run_scan(&opts, cancel, pause, |prog| {
                if prog.done || last_emit.elapsed() >= Duration::from_millis(120) {
                    last_emit = Instant::now();
                    let _ = ctrl.proxy.send_event(UserEvent::ScanProgress(prog.clone()));
                }
            });

            if paused_trim {
                let _ = drive_info::set_ntfs_trim_paused(false);
            }

            let stats = ScanStats::from_items(&found);
            {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                st.results = found;
                st.last_stats = stats;
                st.last_progress = Some(final_prog.clone());
                st.is_scanning = false;
                st.is_paused = false;
            }
            let _ = ctrl.proxy.send_event(UserEvent::ScanFinished(final_prog));
        });
    }
}

fn handle_ipc(ctrl: &AppController, window: &Window, tray: &tray::TrayHandle, msg: IpcMessage) {
    match msg.cmd.as_str() {
        "ui_ready" | "init" => {
            let _ = ctrl.proxy.send_event(UserEvent::UiReady);
            ctrl.push_state();
            let catalog = signatures::full_extension_catalog();
            if let Ok(json_str) = serde_json::to_string(&catalog) {
                ctrl.eval_js(format!("window.__stormReceiveCatalog({json_str});"));
            }
        }
        "window_minimize" => window.set_minimized(true),
        "window_toggle_maximize" => window.set_maximized(!window.is_maximized()),
        "window_hide_to_tray" => {
            let close_to_tray = ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).settings.close_to_tray;
            if close_to_tray {
                window.set_visible(false);
            } else {
                ctrl.eval_js("window.__stormRequestExit && window.__stormRequestExit();".to_string());
            }
        }
        "window_drag" => { let _ = window.drag_window(); }
        "win_quit" => {
            let _ = ctrl.proxy.send_event(UserEvent::TrayQuit);
        }
        "refresh_drives" => {
            ctrl.refresh_drives_async();
        }
        "elevate_admin" => {
            match drive_info::relaunch_as_admin() {
                Ok(_) => { let _ = ctrl.proxy.send_event(UserEvent::TrayQuit); }
                Err(e) => ctrl.toast("error", &e),
            }
        }
        "toggle_trim_guard" => {
            let pause = msg.payload.get("pause").and_then(|v| v.as_bool()).unwrap_or(true);
            match drive_info::set_ntfs_trim_paused(pause) {
                Ok(_) => {
                    ctrl.toast("success", if pause { "NTFS TRIM paused (DisableDeleteNotify = 1)" } else { "NTFS TRIM restored (DisableDeleteNotify = 0)" });
                    ctrl.refresh_drives_async();
                }
                Err(e) => ctrl.toast("error", &e),
            }
        }
        "create_vss_snapshot" => {
            let drv = msg.payload.get("drive").and_then(|v| v.as_str()).unwrap_or("C:").to_string();
            let c = ctrl.clone();
            std::thread::spawn(move || {
                match vss::create_vss_snapshot(&drv) {
                    Ok(snap) => {
                        c.toast("success", &format!("VSS snapshot created for {}", snap.drive_letter));
                        c.refresh_drives_async();
                    }
                    Err(e) => c.toast("error", &e),
                }
            });
        }
        "open_disk_image" => {
            if let Some(path) = pick_file_dialog(false, "Disk Images (*.img;*.dd;*.raw;*.bin;*.vhd)\0*.img;*.dd;*.raw;*.bin;*.vhd\0All Files (*.*)\0*.*\0\0", "img", "") {
                match drive_info::drive_info_from_image(&path) {
                    Ok(di) => {
                        let id = di.id.clone();
                        let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.mounted_images.retain(|x| x.raw_path != di.raw_path);
                        st.mounted_images.push(di);
                        drop(st);
                        ctrl.push_state();
                        ctrl.toast("success", &format!("Mounted image: {id}"));
                    }
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        "start_scan" => ctrl.start_scan(&msg.payload),
        "pause_scan" => {
            let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
            let new_p = !st.is_paused;
            st.is_paused = new_p;
            st.scan_pause.store(new_p, Ordering::Relaxed);
            drop(st);
            ctrl.push_state();
        }
        "cancel_scan" => {
            let st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
            st.scan_cancel.store(true, Ordering::Relaxed);
            st.scan_pause.store(false, Ordering::Relaxed);
        }
        "query_results" => {
            let res = ctrl.query_results_json(&msg.payload);
            if let Ok(js_val) = serde_json::to_string(&res) {
                ctrl.eval_js(format!("window.__stormReceiveResults({js_val});"));
            }
        }
        "preview_item" => {
            let item_id = msg.payload.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (item_opt, raw_path, is_img) = {
                let st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                let it = st.results.iter().find(|x| x.id == item_id).cloned();
                (it, st.last_scan_drive_path.clone(), st.last_scan_is_image)
            };
            if let Some(it) = item_opt {
                let c = ctrl.clone();
                std::thread::spawn(move || {
                    let pv = preview::generate_preview(&it, &raw_path, is_img);
                    if let Ok(js) = serde_json::to_string(&pv) {
                        c.eval_js(format!("window.__stormReceivePreview({js});"));
                    }
                });
            }
        }
        "pick_folder" => {
            let purpose = msg.payload.get("purpose").and_then(|v| v.as_str()).unwrap_or("recovery").to_string();
            let title = msg.payload.get("title").and_then(|v| v.as_str()).unwrap_or("Select Folder").to_string();
            let c = ctrl.clone();
            std::thread::spawn(move || {
                if let Some(pb) = pick_folder_dialog(&title) {
                    let ps = pb.to_string_lossy().to_string();
                    c.eval_js(format!("window.__stormFolderPicked({}, {});", js_escape(&purpose), js_escape(&ps)));
                }
            });
        }
        "recover_items" => {
            let dest_str = msg.payload.get("dest_dir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let force_same_drive = msg.payload.get("force_same_drive").and_then(|v| v.as_bool()).unwrap_or(false);
            let preserve_structure = msg.payload.get("preserve_structure").and_then(|v| v.as_bool()).unwrap_or(true);
            let ids: HashSet<String> = msg
                .payload
                .get("ids")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if dest_str.is_empty() || ids.is_empty() {
                ctrl.toast("error", "Select files and a destination folder first");
                return;
            }
            let (selected, raw_path, is_img, same_guard) = {
                let st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                let sel: Vec<RecoveredItem> = st.results.iter().filter(|x| ids.contains(&x.id)).cloned().collect();
                (sel, st.last_scan_drive_path.clone(), st.last_scan_is_image, st.settings.same_drive_guard)
            };
            if same_guard && !force_same_drive && !is_img {
                if let Some(first) = selected.first() {
                    if recover::is_same_drive_overwrite_risk(&first.source_drive, &dest_str) {
                        ctrl.eval_js(format!("window.__stormWarnSameDrive({}, {});", js_escape(&first.source_drive), js_escape(&dest_str)));
                        return;
                    }
                }
            }
            let c = ctrl.clone();
            std::thread::spawn(move || {
                let outcome = recover::recover_items(&selected, PathBuf::from(&dest_str).as_path(), &raw_path, is_img, preserve_structure);
                if let Ok(js) = serde_json::to_string(&outcome) {
                    c.eval_js(format!("window.__stormReceiveRecoveryResult({js});"));
                }
            });
        }
        "export_report" => {
            let fmt = msg.payload.get("format").and_then(|v| v.as_str()).unwrap_or("csv");
            let (filter, ext, def_name) = match fmt {
                "json" => ("JSON (*.json)\0*.json\0\0", "json", "storm_recovery_report.json"),
                "txt" => ("Text (*.txt)\0*.txt\0\0", "txt", "storm_recovery_report.txt"),
                _ => ("CSV (*.csv)\0*.csv\0\0", "csv", "storm_recovery_report.csv"),
            };
            if let Some(dest) = pick_file_dialog(true, filter, ext, def_name) {
                let items = ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).results.clone();
                match recover::export_report(&items, &dest, fmt) {
                    Ok(_) => ctrl.toast("success", &format!("Report saved: {}", dest.display())),
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        "save_session" => {
            if let Some(dest) = pick_file_dialog(true, "STORM Session (*.srscan.json)\0*.srscan.json\0\0", "json", "session.srscan.json") {
                let st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                let sess = ScanSessionFile {
                    app: "STORM RECOVERY".to_string(),
                    version: updater::current_version().to_string(),
                    saved_at: chrono::Utc::now().to_rfc3339(),
                    drive_id: st.last_scan_drive_path.clone(),
                    file_system: "MULTI".to_string(),
                    mode: ScanMode::TrimRescue,
                    items: st.results.clone(),
                };
                match recover::save_session(&sess, &dest) {
                    Ok(_) => ctrl.toast("success", "Scan session saved"),
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        "load_session" => {
            if let Some(src) = pick_file_dialog(false, "STORM Session (*.srscan.json;*.json)\0*.srscan.json;*.json\0\0", "json", "") {
                match recover::load_session(&src) {
                    Ok(sess) => {
                        let stats = ScanStats::from_items(&sess.items);
                        let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.results = sess.items;
                        st.last_stats = stats;
                        st.last_scan_drive_path = sess.drive_id;
                        drop(st);
                        ctrl.push_state();
                        ctrl.eval_js("window.__stormOnSessionLoaded && window.__stormOnSessionLoaded();".to_string());
                        ctrl.toast("success", "Scan session loaded");
                    }
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        "shield_sync_now" => {
            let (folders, max_mb, ret) = {
                let st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                (st.settings.shield_folders.clone(), st.settings.shield_max_mb, st.settings.shield_retention_days)
            };
            let c = ctrl.clone();
            std::thread::spawn(move || {
                let count = shield::sync_shield_folders(&folders, max_mb, ret);
                c.push_state();
                c.toast("success", &format!("Deletion Shield updated: {count} files protected"));
            });
        }
        "shield_clear_vault" => {
            let freed = shield::clear_shield_vault();
            ctrl.push_state();
            ctrl.toast("success", &format!("Shield vault cleared ({} KB freed)", freed / 1024));
        }
        "shield_restore_entry" => {
            let id = msg.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let entry = shield::list_shield_entries().into_iter().find(|e| e.id == id);
            if let Some(e) = entry {
                let dst = PathBuf::from(&e.original_path);
                if let Some(p) = dst.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                match std::fs::copy(&e.vault_path, &dst) {
                    Ok(_) => ctrl.toast("success", &format!("Restored: {}", e.name)),
                    Err(err) => ctrl.toast("error", &format!("Restore failed: {err}")),
                }
            }
        }
        "add_custom_signature" => {
            if let Ok(sig) = serde_json::from_value::<CustomSignature>(msg.payload.clone()) {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                st.settings.custom_signatures.retain(|x| x.id != sig.id);
                st.settings.custom_signatures.push(sig);
                let _ = storage::save_settings(&st.settings);
                drop(st);
                ctrl.push_state();
                ctrl.toast("success", "Custom signature saved");
            }
        }
        "remove_custom_signature" => {
            let id = msg.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
            st.settings.custom_signatures.retain(|x| x.id != id);
            let _ = storage::save_settings(&st.settings);
            drop(st);
            ctrl.push_state();
        }
        "update_settings" => {
            let (theme, accent, eff_lang) = {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                let s = &mut st.settings;
                if let Some(v) = msg.payload.get("theme").and_then(|x| x.as_str()) { s.theme = v.to_string(); }
                if let Some(v) = msg.payload.get("accent").and_then(|x| x.as_str()) { s.accent = v.to_string(); }
                if let Some(v) = msg.payload.get("font").and_then(|x| x.as_str()) { s.font = v.to_string(); }
                if let Some(v) = msg.payload.get("scale").and_then(|x| x.as_str()) { s.scale = v.to_string(); }
                if let Some(v) = msg.payload.get("language").and_then(|x| x.as_str()) { s.language = storage::normalize_language_code(v); }
                if let Some(v) = msg.payload.get("close_to_tray").and_then(|x| x.as_bool()) { s.close_to_tray = v; }
                if let Some(v) = msg.payload.get("auto_check_updates").and_then(|x| x.as_bool()) { s.auto_check_updates = v; }
                if let Some(v) = msg.payload.get("sidebar_collapsed").and_then(|x| x.as_bool()) { s.sidebar_collapsed = v; }
                if let Some(v) = msg.payload.get("settings_modal_w").and_then(|x| x.as_u64()) { s.settings_modal_w = Some(v as u32); }
                if let Some(v) = msg.payload.get("settings_modal_h").and_then(|x| x.as_u64()) { s.settings_modal_h = Some(v as u32); }
                if let Some(v) = msg.payload.get("worker_threads").and_then(|x| x.as_u64()) { s.worker_threads = v.clamp(1, 16) as u32; }
                if let Some(v) = msg.payload.get("fast_skip_trim_zeros").and_then(|x| x.as_bool()) { s.fast_skip_trim_zeros = v; }
                if let Some(v) = msg.payload.get("show_trim_zeroed").and_then(|x| x.as_bool()) { s.show_trim_zeroed = v; }
                if let Some(v) = msg.payload.get("preserve_structure").and_then(|x| x.as_bool()) { s.preserve_structure = v; }
                if let Some(v) = msg.payload.get("same_drive_guard").and_then(|x| x.as_bool()) { s.same_drive_guard = v; }
                if let Some(v) = msg.payload.get("auto_pause_trim_on_scan").and_then(|x| x.as_bool()) { s.auto_pause_trim_on_scan = v; }
                if let Some(v) = msg.payload.get("max_carve_mb").and_then(|x| x.as_u64()) { s.max_carve_mb = v.clamp(64, 102400); }
                if let Some(v) = msg.payload.get("default_recovery_dir").and_then(|x| x.as_str()) { s.default_recovery_dir = v.to_string(); }
                if let Some(v) = msg.payload.get("shield_enabled").and_then(|x| x.as_bool()) { s.shield_enabled = v; }
                if let Some(arr) = msg.payload.get("shield_folders").and_then(|x| x.as_array()) {
                    s.shield_folders = arr.iter().filter_map(|x| x.as_str().map(|f| f.to_string())).collect();
                }
                if let Some(v) = msg.payload.get("shield_max_mb").and_then(|x| x.as_u64()) { s.shield_max_mb = v.clamp(32, 16384); }
                if let Some(v) = msg.payload.get("shield_retention_days").and_then(|x| x.as_u64()) { s.shield_retention_days = v.clamp(1, 365) as u32; }
                let _ = storage::save_settings(s);
                (s.theme.clone(), s.accent.clone(), storage::resolve_effective_language(&s.language))
            };
            tray.update_theme(&theme, &accent, &eff_lang);
            ctrl.push_state();
        }
        "check_updates" => {
            let manual = msg.payload.get("manual").and_then(|v| v.as_bool()).unwrap_or(true);
            ctrl.check_updates_async(manual);
        }
        "skip_update_version" => {
            if let Some(ver) = msg.payload.get("version").and_then(|v| v.as_str()) {
                let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                st.settings.skipped_update_version = Some(ver.trim_start_matches('v').to_string());
                let _ = storage::save_settings(&st.settings);
            }
        }
        "download_update" => {
            let mirror = msg.payload.get("mirror").and_then(|v| v.as_str()).unwrap_or("storm");
            let info_opt = ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).last_update_info.clone();
            if let Some(mut info) = info_opt {
                if mirror == "github" && !info.github_download_url.is_empty() {
                    info.download_url = info.github_download_url.clone();
                    info.asset_name = info.github_asset_name.clone();
                    info.asset_size = info.github_asset_size;
                } else if !info.sgw_download_url.is_empty() {
                    info.download_url = info.sgw_download_url.clone();
                    info.asset_name = info.sgw_asset_name.clone();
                    info.asset_size = info.sgw_asset_size;
                }
                let c = ctrl.clone();
                let http = ctrl.http.clone();
                ctrl.rt.spawn(async move {
                    match updater::download_installer(&http, &info, |dl, tot, pct| {
                        let _ = c.proxy.send_event(UserEvent::UpdateProgress(dl, tot, pct));
                    }).await {
                        Ok(path) => {
                            let _ = open::that_detached(&path);
                            let _ = c.proxy.send_event(UserEvent::TrayQuit);
                        }
                        Err(err) => {
                            c.eval_js(format!("window.__stormUpdateDownloadError && window.__stormUpdateDownloadError({});", js_escape(&err)));
                        }
                    }
                });
            }
        }
        "open_url" => {
            if let Some(u) = msg.payload.get("url").and_then(|v| v.as_str()) {
                if u.starts_with("https://") || u.starts_with("http://") {
                    let _ = open::that_detached(u);
                }
            }
        }
        "open_data_dir" => {
            let _ = open::that_detached(storage::app_data_dir());
        }
        "open_path" => {
            if let Some(p) = msg.payload.get("path").and_then(|v| v.as_str()) {
                if !p.is_empty() {
                    let _ = open::that_detached(p);
                }
            }
        }
        "export_backup" => {
            if let Some(dest) = pick_file_dialog(true, "JSON Backup (*.json)\0*.json\0\0", "json", "storm_recovery_settings.json") {
                let s = ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).settings.clone();
                match storage::export_settings_backup(&dest, &s) {
                    Ok(_) => ctrl.toast("success", "Settings backup exported"),
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        "import_backup" => {
            if let Some(src) = pick_file_dialog(false, "JSON Backup (*.json)\0*.json\0\0", "json", "") {
                match storage::import_settings_backup(&src) {
                    Ok(s) => {
                        {
                            let mut st = ctrl.state.lock().unwrap_or_else(|e| e.into_inner());
                            st.settings = s;
                        }
                        ctrl.push_state();
                        ctrl.toast("success", "Settings backup imported");
                    }
                    Err(e) => ctrl.toast("error", &e),
                }
            }
        }
        _ => {}
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let aumid = to_wide("STORM.RECOVERY");
        let _ = SetCurrentProcessExplicitAppUserModelID(aumid.as_ptr());
    }

    if activate_existing_instance() {
        return;
    }

    let settings = storage::load_settings();
    let app_icon_data_uri = format!("data:image/png;base64,{}", B64.encode(ICON_PNG_BYTES));
    let initial_drives = drive_info::enumerate_drives();
    let initial_snaps = vss::list_vss_snapshots();
    let catalog_count = signatures::full_extension_catalog().len();

    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build() {
        Ok(r) => Arc::new(r),
        Err(_) => return,
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let initial_bg = models::theme_bg_rgba(&settings.theme);
    let initial_theme = settings.theme.clone();
    let initial_accent = settings.accent.clone();
    let initial_eff_lang = storage::resolve_effective_language(&settings.language);
    let auto_check_upd = settings.auto_check_updates;

    let state = Arc::new(Mutex::new(BackendState {
        settings,
        drives: initial_drives,
        mounted_images: Vec::new(),
        vss_snapshots: initial_snaps,
        results: Vec::new(),
        last_scan_drive_path: String::new(),
        last_scan_is_image: false,
        last_progress: None,
        last_stats: ScanStats::default(),
        is_scanning: false,
        is_paused: false,
        scan_cancel: Arc::new(AtomicBool::new(false)),
        scan_pause: Arc::new(AtomicBool::new(false)),
        last_update_info: None,
        app_icon_data_uri: app_icon_data_uri.clone(),
        catalog_count,
    }));

    let ctrl = AppController { state, http, rt, proxy: proxy.clone() };

    let win_icon = load_window_icon();
    let mut wb = WindowBuilder::new()
        .with_title(APP_TITLE)
        .with_inner_size(LogicalSize::new(1380.0, 840.0))
        .with_min_inner_size(LogicalSize::new(1140.0, 680.0))
        .with_decorations(false)
        .with_visible(false);
    if let Some(ic) = win_icon {
        wb = wb.with_window_icon(Some(ic));
    }
    let Ok(window) = wb.build(&event_loop) else { return };

    let hwnd = window.hwnd();
    unsafe {
        let dark: i32 = if initial_theme == "day" { 0 } else { 1 };
        let _ = DwmSetWindowAttribute(hwnd as HWND, 20, &dark as *const _ as *const _, 4);
    }

    let taskbar_ctrl = taskbar::TaskbarController::new();
    taskbar_ctrl.set_thumbnail_tooltip(hwnd, APP_TITLE);

    let tray_handle = tray::spawn_tray(
        proxy.clone(),
        &initial_theme,
        &initial_accent,
        &initial_eff_lang,
    );

    let bundled_html = UI_INDEX_HTML
        .replace(
            "<!--STORM_CSS-->",
            &format!("<style>\n{}\n{}\n</style>", embedded_fonts::UI_FONTS_CSS, UI_STYLES_CSS),
        )
        .replace(
            "<!--STORM_JS-->",
            &format!("<script>\n{UI_I18N_JS}\n</script>\n<script>\n{UI_GUIDE_JS}\n</script>\n<script>\n{UI_APP_JS}\n</script>"),
        )
        .replace("src=\"/icon.png\"", &format!("src=\"{app_icon_data_uri}\""));

    let mut web_ctx = WebContext::new(Some(storage::webview_data_dir()));
    let ipc_ctrl = ctrl.clone();
    let webview_res = WebViewBuilder::new_with_web_context(&mut web_ctx)
        .with_background_color(initial_bg)
        .with_custom_protocol("storm".into(), move |_id, request| {
            let path = request.uri().path();
            if let Some(bytes) = embedded_fonts::get_font(path) {
                return Response::builder().header(CONTENT_TYPE, "font/woff2").body(bytes.to_vec().into()).unwrap();
            }
            match path {
                "/icon.png" => Response::builder().header(CONTENT_TYPE, "image/png").body(ICON_PNG_BYTES.to_vec().into()).unwrap(),
                "/guide/drives.png" => Response::builder().header(CONTENT_TYPE, "image/png").body(GUIDE_DRIVES_PNG.to_vec().into()).unwrap(),
                "/guide/files.png" => Response::builder().header(CONTENT_TYPE, "image/png").body(GUIDE_FILES_PNG.to_vec().into()).unwrap(),
                "/guide/shield.png" => Response::builder().header(CONTENT_TYPE, "image/png").body(GUIDE_SHIELD_PNG.to_vec().into()).unwrap(),
                "/guide/settings.png" => Response::builder().header(CONTENT_TYPE, "image/png").body(GUIDE_SETTINGS_PNG.to_vec().into()).unwrap(),
                _ => Response::builder().header(CONTENT_TYPE, "text/html; charset=utf-8").body(bundled_html.as_bytes().to_vec().into()).unwrap(),
            }
        })
        .with_ipc_handler(move |req| {
            if let Ok(msg) = serde_json::from_str::<IpcMessage>(req.body()) {
                let _ = ipc_ctrl.proxy.send_event(UserEvent::EvalJs(format!("__IPC__:{}" , req.body())));
                let _ = msg;
            }
        })
        .with_url("http://storm.localhost/index.html")
        .build(&window);

    let Ok(webview) = webview_res else { return };

    // Background silent auto-update check (non-blocking, silent when up-to-date)
    if auto_check_upd {
        let c = ctrl.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            c.check_updates_async(false);
        });
    }

    let mut shown = false;
    let start_instant = Instant::now();
    let ipc_exec_ctrl = ctrl.clone();
    let tray_loop = tray_handle;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));

        if !shown && start_instant.elapsed() >= Duration::from_millis(2400) {
            window.set_visible(true);
            shown = true;
        }

        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                let close_to_tray = ipc_exec_ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).settings.close_to_tray;
                if close_to_tray {
                    window.set_visible(false);
                } else {
                    let _ = webview.evaluate_script("window.__stormRequestExit && window.__stormRequestExit();");
                }
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => {
                let max = window.is_maximized();
                let _ = webview.evaluate_script(&format!("window.__stormWindowState && window.__stormWindowState({{maximized:{max}}});"));
            }
            Event::UserEvent(ue) => match ue {
                UserEvent::UiReady => {
                    if !shown {
                        window.set_visible(true);
                        shown = true;
                    }
                }
                UserEvent::PushState(payload) => {
                    if let Ok(json_str) = serde_json::to_string(&payload) {
                        let _ = webview.evaluate_script(&format!("window.__stormReceiveState && window.__stormReceiveState({json_str});"));
                    }
                }
                UserEvent::Toast { kind, text } => {
                    let _ = webview.evaluate_script(&format!("window.__stormToast && window.__stormToast({}, {});", js_escape(&kind), js_escape(&text)));
                }
                UserEvent::EvalJs(script) => {
                    if let Some(raw_ipc) = script.strip_prefix("__IPC__:") {
                        if let Ok(msg) = serde_json::from_str::<IpcMessage>(raw_ipc) {
                            handle_ipc(&ipc_exec_ctrl, &window, &tray_loop, msg);
                        }
                    } else {
                        let _ = webview.evaluate_script(&script);
                    }
                }
                UserEvent::ScanProgress(prog) => {
                    if let Ok(js) = serde_json::to_string(&prog) {
                        let _ = webview.evaluate_script(&format!("window.__stormScanProgress && window.__stormScanProgress({js});"));
                    }
                }
                UserEvent::ScanFinished(prog) => {
                    if let Ok(js) = serde_json::to_string(&prog) {
                        let _ = webview.evaluate_script(&format!("window.__stormScanFinished && window.__stormScanFinished({js});"));
                    }
                    ipc_exec_ctrl.push_state();
                }
                UserEvent::TrayShow => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                }
                UserEvent::TrayAbout => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    let _ = webview.evaluate_script("window.__stormOpenAbout && window.__stormOpenAbout();");
                }
                UserEvent::TrayRefresh => {
                    ipc_exec_ctrl.refresh_drives_async();
                }
                UserEvent::TrayQuit => {
                    tray_loop.shutdown();
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::UpdateChecked(info, manual) => {
                    if let Ok(js) = serde_json::to_string(&info) {
                        let _ = webview.evaluate_script(&format!("window.__stormOnUpdateChecked && window.__stormOnUpdateChecked({js}, {manual});"));
                    }
                }
                UserEvent::UpdateProgress(dl, tot, pct) => {
                    let _ = webview.evaluate_script(&format!("window.__stormOnUpdateProgress && window.__stormOnUpdateProgress({dl}, {tot}, {pct});"));
                }
            },
            _ => {}
        }
    });
}
