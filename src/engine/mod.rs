pub mod artifacts;
pub mod carver;
pub mod drive_info;
pub mod fs_other;
pub mod ntfs;
pub mod ntfs_journal;
pub mod preview;
pub mod raw_io;
pub mod recover;
pub mod recycle_bin;
pub mod shield;
pub mod signatures;
pub mod vss;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    Quick,
    Deep,
    TrimRescue,
}

impl Default for ScanMode {
    fn default() -> Self {
        Self::TrimRescue
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoverySource {
    RecycleBin,
    VssSnapshot,
    NtfsMftResident,
    NtfsMftNonResident,
    NtfsLogFile,
    NtfsUsnJournal,
    NtfsI30Slack,
    FatDeleted,
    ExFatDeleted,
    ExtDeleted,
    RefsJournal,
    DeepCarved,
    AppArtifact,
    ShieldVault,
}

impl RecoverySource {
    pub fn as_key(&self) -> &'static str {
        match self {
            Self::RecycleBin => "recycle_bin",
            Self::VssSnapshot => "vss_snapshot",
            Self::NtfsMftResident => "ntfs_mft_resident",
            Self::NtfsMftNonResident => "ntfs_mft_non_resident",
            Self::NtfsLogFile => "ntfs_log_file",
            Self::NtfsUsnJournal => "ntfs_usn_journal",
            Self::NtfsI30Slack => "ntfs_i30_slack",
            Self::FatDeleted => "fat_deleted",
            Self::ExFatDeleted => "exfat_deleted",
            Self::ExtDeleted => "ext_deleted",
            Self::RefsJournal => "refs_journal",
            Self::DeepCarved => "deep_carved",
            Self::AppArtifact => "app_artifact",
            Self::ShieldVault => "shield_vault",
        }
    }

    pub fn is_trim_immune(&self) -> bool {
        matches!(
            self,
            Self::RecycleBin
                | Self::VssSnapshot
                | Self::NtfsMftResident
                | Self::NtfsLogFile
                | Self::NtfsI30Slack
                | Self::AppArtifact
                | Self::ShieldVault
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Excellent,
    Good,
    Partial,
    TrimZeroed,
    Overwritten,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataRun {
    /// Logical Cluster Number on the volume; None means sparse (zero-filled) run.
    pub lcn: Option<i64>,
    /// Number of clusters in this run.
    pub length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    pub id: String,
    pub letter: Option<String>,
    pub label: String,
    pub file_system: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub drive_type: String,
    pub physical_model: String,
    pub bus_type: String,
    pub physical_disk_number: Option<u32>,
    pub volume_byte_offset: u64,
    pub is_ssd: bool,
    pub is_nvme: bool,
    pub trim_supported: bool,
    /// OS DisableDeleteNotify value: 0 = Active, 1 = Paused/Disabled, None = Unknown/N/A
    pub disable_delete_notify: Option<u32>,
    pub trim_active: bool,
    pub is_system_drive: bool,
    pub is_image_file: bool,
    pub sector_size: u32,
    pub cluster_size: u32,
    pub raw_path: String,
    pub vss_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VssSnapshotInfo {
    pub id: String,
    pub device_object: String,
    pub volume_name: String,
    pub drive_letter: String,
    pub created_at: String,
    pub provider_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomSignature {
    pub id: String,
    pub ext: String,
    pub category: String,
    pub description: String,
    pub header_hex: String,
    pub header_offset: usize,
    pub footer_hex: Option<String>,
    pub max_size_bytes: u64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveredItem {
    pub id: String,
    pub name: String,
    pub full_path: String,
    pub parent_path: String,
    pub ext: String,
    pub category: String,
    pub size: u64,
    pub is_dir: bool,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub deleted_at: Option<String>,
    pub source: RecoverySource,
    pub health: HealthStatus,
    pub health_pct: u8,
    pub trim_status: String,
    pub resident: bool,
    pub mft_record: Option<u64>,
    pub data_runs: Vec<DataRun>,
    pub cluster_size: u32,
    pub source_drive: String,
    pub physical_offset: Option<u64>,
    pub vss_path: Option<String>,
    pub real_source_path: Option<String>,
    pub resident_bytes_b64: Option<String>,
    pub compressed: bool,
    pub notes: String,
}

impl RecoveredItem {
    /// Lightweight clone omitting inline base64 payload for fast IPC listing.
    pub fn to_summary(&self) -> Self {
        let mut c = self.clone();
        c.resident_bytes_b64 = None;
        c
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanOptions {
    pub drive_id: String,
    pub raw_path: String,
    pub drive_letter: Option<String>,
    pub file_system: String,
    pub is_image_file: bool,
    pub mode: ScanMode,
    pub target_subdir: Option<String>,
    pub enable_recycle_bin: bool,
    pub enable_vss: bool,
    pub enable_mft_raw: bool,
    pub enable_journal_i30: bool,
    pub enable_carver: bool,
    pub enable_artifacts: bool,
    pub fast_skip_trim_zeros: bool,
    pub max_carve_mb: u64,
    pub worker_threads: usize,
    pub enabled_extensions: Vec<String>,
    pub custom_signatures: Vec<CustomSignature>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanStats {
    pub total_items: usize,
    pub total_dirs: usize,
    pub total_bytes: u64,
    pub excellent_count: usize,
    pub good_count: usize,
    pub partial_count: usize,
    pub trim_zeroed_count: usize,
    pub overwritten_count: usize,
    pub trim_immune_count: usize,
    pub by_source: std::collections::BTreeMap<String, usize>,
    pub by_category: std::collections::BTreeMap<String, usize>,
}

impl ScanStats {
    pub fn from_items(items: &[RecoveredItem]) -> Self {
        let mut s = Self::default();
        for it in items {
            s.total_items += 1;
            if it.is_dir {
                s.total_dirs += 1;
            } else {
                s.total_bytes = s.total_bytes.saturating_add(it.size);
            }
            match it.health {
                HealthStatus::Excellent => s.excellent_count += 1,
                HealthStatus::Good => s.good_count += 1,
                HealthStatus::Partial => s.partial_count += 1,
                HealthStatus::TrimZeroed => s.trim_zeroed_count += 1,
                HealthStatus::Overwritten => s.overwritten_count += 1,
            }
            if it.source.is_trim_immune() {
                s.trim_immune_count += 1;
            }
            *s.by_source.entry(it.source.as_key().to_string()).or_insert(0) += 1;
            *s.by_category.entry(it.category.clone()).or_insert(0) += 1;
        }
        s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanProgress {
    pub phase: String,
    pub pct: u8,
    pub bytes_scanned: u64,
    pub total_bytes: u64,
    pub speed_mbs: f64,
    pub zero_blocks_skipped: u64,
    pub files_found: usize,
    pub trim_immune_found: usize,
    pub elapsed_ms: u64,
    pub eta_secs: Option<u64>,
    pub message: String,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewData {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub image_data_uri: Option<String>,
    pub text_content: Option<String>,
    pub hex_lines: Vec<HexLine>,
    pub entropy: f32,
    pub zero_pct: f32,
    pub magic_label: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HexLine {
    pub offset: String,
    pub hex: String,
    pub ascii: String,
    pub is_zero: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryResult {
    pub recovered_count: usize,
    pub failed_count: usize,
    pub total_bytes: u64,
    pub dest_dir: String,
    pub items: Vec<RecoveredFileOutcome>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveredFileOutcome {
    pub id: String,
    pub name: String,
    pub dest_path: String,
    pub size: u64,
    pub sha256: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSessionFile {
    pub app: String,
    pub version: String,
    pub saved_at: String,
    pub drive_id: String,
    pub file_system: String,
    pub mode: ScanMode,
    pub items: Vec<RecoveredItem>,
}

pub fn categorize_extension(ext: &str) -> &'static str {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "icns"
        | "svg" | "psd" | "psb" | "heic" | "heif" | "avif" | "jxl" | "cr2" | "cr3" | "nef"
        | "nrw" | "arw" | "srf" | "dng" | "raf" | "orf" | "rw2" | "pef" | "srw" | "raw"
        | "dds" | "tga" | "hdr" | "exr" | "pcx" | "xcf" | "ai" | "eps" | "cdr" | "jp2"
        | "cur" => "images",
        "pdf" | "doc" | "docx" | "docm" | "dotx" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx"
        | "pptm" | "rtf" | "odt" | "ods" | "odp" | "odg" | "epub" | "mobi" | "azw3" | "fb2"
        | "djvu" | "xps" | "chm" | "txt" | "md" | "csv" | "tsv" | "pages" | "numbers"
        | "key" | "tex" | "wps" => "documents",
        "mp4" | "m4v" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "f4v" | "mpg"
        | "mpeg" | "m2ts" | "mts" | "ts" | "vob" | "3gp" | "3g2" | "ogv" | "asf" | "rm"
        | "rmvb" | "mxf" | "braw" | "r3d" | "swf" => "video",
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" | "aiff"
        | "aif" | "ape" | "wv" | "mid" | "midi" | "amr" | "ac3" | "dts" | "mka" | "ra"
        | "snd" | "au" | "s3m" | "xm" | "it" | "mod" | "nsf" | "spc" => "audio",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "lz4" | "lzma" | "cab"
        | "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "qcow2" | "dmg" | "wim" | "esd"
        | "arj" | "lzh" | "ace" | "cpio" | "apk" | "ipa" | "xpi" | "crx" | "jar" | "nupkg"
        | "msi" | "deb" | "rpm" => "archives",
        "sqlite" | "sqlite3" | "db" | "db3" | "mdb" | "accdb" | "fdb" | "bak" | "pst" | "ost"
        | "eml" | "msg" | "mbox" | "vcf" | "ics" | "ldif" | "reg" | "evtx" | "evt" | "dmp"
        | "pf" | "lnk" | "torrent" | "kdbx" => "databases",
        "exe" | "dll" | "sys" | "ocx" | "scr" | "elf" | "so" | "dylib" | "wasm" | "class"
        | "pyc" | "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "kt" | "go" | "py"
        | "js" | "jsx" | "tsx" | "html" | "htm" | "css" | "scss" | "xml" | "json"
        | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "log" | "sql" | "sh" | "bat"
        | "ps1" | "php" | "rb" | "lua" | "swift" | "dart" | "r" | "pl" => "code",
        "blend" | "fbx" | "obj" | "stl" | "gltf" | "glb" | "dae" | "3ds" | "max" | "ma"
        | "dwg" | "dxf" | "step" | "stp" | "iges" | "igs" | "skp" | "ttf" | "otf" | "woff"
        | "woff2" | "eot" | "fon" | "pak" | "wad" | "nsp" | "xci" | "nds" | "gba" | "sfc"
        | "smc" | "nes" | "n64" | "z64" | "rom" | "sav" | "srm" | "bin" | "cue" | "chd" => "assets3d",
        _ => "other",
    }
}

pub fn extract_extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 12 => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn filetime_to_iso(ft: u64) -> Option<String> {
    if ft == 0 || ft < 116_444_736_000_000_000 {
        return None;
    }
    let unix_100ns = ft.saturating_sub(116_444_736_000_000_000);
    let secs = (unix_100ns / 10_000_000) as i64;
    let nanos = ((unix_100ns % 10_000_000) * 100) as u32;
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, nanos).map(|dt| dt.to_rfc3339())
}

pub fn unix_to_iso(secs: i64) -> Option<String> {
    if secs <= 0 {
        return None;
    }
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0).map(|dt| dt.to_rfc3339())
}

pub fn make_item_id(source: RecoverySource, drive: &str, key: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(source.as_key().as_bytes());
    h.update(b"|");
    h.update(drive.as_bytes());
    h.update(b"|");
    h.update(key.as_bytes());
    let digest = h.finalize();
    format!("{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3],
        digest[4], digest[5], digest[6], digest[7])
}

/// Orchestrates all 7 recovery layers with live progress streaming and NVMe TRIM awareness.
pub fn run_scan<F>(
    opts: &ScanOptions,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    mut on_progress: F,
) -> (Vec<RecoveredItem>, ScanProgress)
where
    F: FnMut(&ScanProgress),
{
    let start = Instant::now();
    let mut items: Vec<RecoveredItem> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut total_bytes_scanned: u64 = 0;
    let mut total_zero_skipped: u64 = 0;
    let total_est_bytes: u64 = if opts.is_image_file {
        std::fs::metadata(&opts.raw_path).map(|m| m.len()).unwrap_or(0)
    } else {
        (opts.max_carve_mb.max(256)) * 1024 * 1024
    };

    let push_unique = |list: &mut Vec<RecoveredItem>, seen: &mut HashSet<String>, mut it: RecoveredItem| {
        if seen.insert(it.id.clone()) {
            if it.ext.is_empty() && !it.is_dir {
                it.ext = extract_extension(&it.name);
            }
            if it.category.is_empty() {
                it.category = if it.is_dir {
                    "folders".to_string()
                } else {
                    categorize_extension(&it.ext).to_string()
                };
            }
            list.push(it);
        }
    };

    let wait_if_paused = |cancel: &AtomicBool, pause: &AtomicBool| -> bool {
        while pause.load(Ordering::Relaxed) {
            if cancel.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        cancel.load(Ordering::Relaxed)
    };

    let emit = |cb: &mut F,
                phase: &str,
                pct: u8,
                scanned: u64,
                zero_skip: u64,
                list: &[RecoveredItem],
                msg: &str,
                done: bool,
                cancelled: bool,
                error: Option<String>| {
        let elapsed_ms = start.elapsed().as_millis() as u64;
        let speed_mbs = if elapsed_ms > 50 {
            (scanned as f64 / (1024.0 * 1024.0)) / (elapsed_ms as f64 / 1000.0)
        } else {
            0.0
        };
        let trim_immune = list.iter().filter(|i| i.source.is_trim_immune()).count();
        let eta_secs = if pct >= 5 && pct < 100 && elapsed_ms > 500 {
            let total_est_ms = (elapsed_ms as f64) * (100.0 / pct as f64);
            Some(((total_est_ms - elapsed_ms as f64).max(0.0) / 1000.0) as u64)
        } else {
            None
        };
        let p = ScanProgress {
            phase: phase.to_string(),
            pct,
            bytes_scanned: scanned,
            total_bytes: total_est_bytes.max(scanned),
            speed_mbs,
            zero_blocks_skipped: zero_skip,
            files_found: list.len(),
            trim_immune_found: trim_immune,
            elapsed_ms,
            eta_secs,
            message: msg.to_string(),
            done,
            cancelled,
            error,
        };
        cb(&p);
        p
    };

    let mut last_err: Option<String> = None;

    // Layer 1: Deletion Shield Vault (always TRIM-immune)
    if !opts.is_image_file {
        emit(&mut on_progress, "shield", 4, total_bytes_scanned, total_zero_skipped, &items, "Checking local Deletion Shield vault...", false, false, None);
        if let Some(ref letter) = opts.drive_letter {
            for it in shield::list_shield_items_for_drive(letter) {
                push_unique(&mut items, &mut seen_ids, it);
            }
        }
    }

    if wait_if_paused(&cancel, &pause) {
        let p = emit(&mut on_progress, "cancelled", 4, total_bytes_scanned, total_zero_skipped, &items, "Scan cancelled", true, true, None);
        return (items, p);
    }

    // Layer 2: Recycle Bin ($I v1/v2 + $R files & folder trees) - 100% TRIM-immune
    if opts.enable_recycle_bin && !opts.is_image_file {
        if let Some(ref letter) = opts.drive_letter {
            emit(&mut on_progress, "recycle_bin", 12, total_bytes_scanned, total_zero_skipped, &items, "Scanning Recycle Bin ($I/$R)...", false, false, None);
            let rb_items = recycle_bin::scan_recycle_bin(letter, opts.target_subdir.as_deref(), &cancel);
            for it in rb_items {
                push_unique(&mut items, &mut seen_ids, it);
            }
        }
    }

    if wait_if_paused(&cancel, &pause) {
        let p = emit(&mut on_progress, "cancelled", 15, total_bytes_scanned, total_zero_skipped, &items, "Scan cancelled", true, true, None);
        return (items, p);
    }

    // Layer 3: Volume Shadow Copies (VSS) - 100% TRIM-immune
    if opts.enable_vss && !opts.is_image_file {
        if let Some(ref letter) = opts.drive_letter {
            emit(&mut on_progress, "vss", 22, total_bytes_scanned, total_zero_skipped, &items, "Enumerating Volume Shadow Copies (VSS)...", false, false, None);
            let snaps = vss::list_vss_snapshots();
            for snap in snaps.iter().filter(|s| s.drive_letter.eq_ignore_ascii_case(letter)) {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let vss_items = vss::scan_vss_deleted(letter, snap, opts.target_subdir.as_deref(), 2500, &cancel);
                for it in vss_items {
                    push_unique(&mut items, &mut seen_ids, it);
                }
            }
        }
    }

    if wait_if_paused(&cancel, &pause) {
        let p = emit(&mut on_progress, "cancelled", 25, total_bytes_scanned, total_zero_skipped, &items, "Scan cancelled", true, true, None);
        return (items, p);
    }

    // Layer 4 & 5: Raw Filesystem Parsing (NTFS MFT/$I30/$LogFile/$UsnJrnl, FAT, exFAT, ReFS, ext2/3/4)
    let raw_open_res = raw_io::RawVolume::open(&opts.raw_path, opts.is_image_file);
    let mut ntfs_bitmap: Option<Vec<u8>> = None;
    let mut ntfs_cluster_size: u32 = 4096;

    match raw_open_res {
        Ok(mut vol) => {
            let fs_upper = if opts.is_image_file {
                fs_other::detect_fs_type(&mut vol).unwrap_or_else(|| opts.file_system.to_ascii_uppercase())
            } else {
                opts.file_system.to_ascii_uppercase()
            };

            if opts.enable_mft_raw && fs_upper == "NTFS" {
                emit(&mut on_progress, "ntfs_mft", 38, total_bytes_scanned, total_zero_skipped, &items, "Streaming raw NTFS $MFT and rebuilding folder tree...", false, false, None);
                let max_records = match opts.mode {
                    ScanMode::Quick => 120_000,
                    ScanMode::Deep | ScanMode::TrimRescue => 450_000,
                };
                match ntfs::scan_ntfs_volume(
                    &mut vol,
                    &opts.drive_id,
                    opts.target_subdir.as_deref(),
                    opts.enable_journal_i30,
                    max_records,
                    &cancel,
                    |pct_local, scanned_bytes, found| {
                        let global_pct = 30 + ((pct_local as u32 * 30) / 100) as u8;
                        emit(
                            &mut on_progress,
                            "ntfs_mft",
                            global_pct,
                            total_bytes_scanned + scanned_bytes,
                            total_zero_skipped,
                            &items,
                            &format!("NTFS $MFT scan: {found} deleted entries found"),
                            false,
                            false,
                            None,
                        );
                    },
                ) {
                    Ok(report) => {
                        total_bytes_scanned = total_bytes_scanned.saturating_add(report.bytes_read);
                        total_zero_skipped = total_zero_skipped.saturating_add(report.zero_blocks_skipped);
                        ntfs_bitmap = report.bitmap;
                        ntfs_cluster_size = report.cluster_size;
                        for it in report.items {
                            push_unique(&mut items, &mut seen_ids, it);
                        }
                    }
                    Err(e) => {
                        last_err = Some(e);
                    }
                }
            } else if opts.enable_mft_raw && (fs_upper == "FAT12" || fs_upper == "FAT16" || fs_upper == "FAT32") {
                emit(&mut on_progress, "fat", 45, total_bytes_scanned, total_zero_skipped, &items, "Scanning FAT directory tables...", false, false, None);
                if let Ok((found, bytes)) = fs_other::scan_fat_volume(&mut vol, &opts.drive_id, &cancel) {
                    total_bytes_scanned = total_bytes_scanned.saturating_add(bytes);
                    for it in found {
                        push_unique(&mut items, &mut seen_ids, it);
                    }
                }
            } else if opts.enable_mft_raw && fs_upper == "EXFAT" {
                emit(&mut on_progress, "exfat", 45, total_bytes_scanned, total_zero_skipped, &items, "Scanning exFAT allocation entries...", false, false, None);
                if let Ok((found, bytes)) = fs_other::scan_exfat_volume(&mut vol, &opts.drive_id, &cancel) {
                    total_bytes_scanned = total_bytes_scanned.saturating_add(bytes);
                    for it in found {
                        push_unique(&mut items, &mut seen_ids, it);
                    }
                }
            } else if opts.enable_mft_raw && (fs_upper == "EXT2" || fs_upper == "EXT3" || fs_upper == "EXT4") {
                emit(&mut on_progress, "ext", 45, total_bytes_scanned, total_zero_skipped, &items, "Scanning ext2/3/4 deleted inodes...", false, false, None);
                if let Ok((found, bytes)) = fs_other::scan_ext_volume(&mut vol, &opts.drive_id, &cancel) {
                    total_bytes_scanned = total_bytes_scanned.saturating_add(bytes);
                    for it in found {
                        push_unique(&mut items, &mut seen_ids, it);
                    }
                }
            }

            // NTFS / ReFS live USN Journal query (works on both NTFS and ReFS)
            if opts.enable_journal_i30 && !opts.is_image_file && (fs_upper == "NTFS" || fs_upper == "REFS") {
                if let Some(ref letter) = opts.drive_letter {
                    emit(&mut on_progress, "usn_journal", 64, total_bytes_scanned, total_zero_skipped, &items, "Querying live USN Change Journal...", false, false, None);
                    let src = if fs_upper == "REFS" { RecoverySource::RefsJournal } else { RecoverySource::NtfsUsnJournal };
                    let usn_items = ntfs_journal::scan_live_usn_journal(letter, &opts.drive_id, src, 2500, &cancel);
                    for it in usn_items {
                        push_unique(&mut items, &mut seen_ids, it);
                    }
                }
            }

            if wait_if_paused(&cancel, &pause) {
                let p = emit(&mut on_progress, "cancelled", 66, total_bytes_scanned, total_zero_skipped, &items, "Scan cancelled", true, true, None);
                return (items, p);
            }

            // Layer 6: Deep Signature Carver (200+ extensions + custom signatures + NVMe zero-skip)
            if opts.enable_carver && !matches!(opts.mode, ScanMode::Quick) {
                emit(&mut on_progress, "carver", 70, total_bytes_scanned, total_zero_skipped, &items, "Running multi-threaded signature carver (NVMe zero-skip active)...", false, false, None);
                let max_bytes = if opts.is_image_file {
                    vol.size()
                } else {
                    opts.max_carve_mb.max(64).saturating_mul(1024 * 1024).min(vol.size())
                };
                let enabled_set: Option<HashSet<String>> = if opts.enabled_extensions.is_empty() {
                    None
                } else {
                    Some(opts.enabled_extensions.iter().map(|s| s.to_ascii_lowercase()).collect())
                };
                let carve_cfg = carver::CarveConfig {
                    drive_id: opts.drive_id.clone(),
                    max_bytes,
                    fast_skip_trim_zeros: opts.fast_skip_trim_zeros,
                    cluster_size: ntfs_cluster_size.max(512),
                    bitmap: ntfs_bitmap,
                    enabled_extensions: enabled_set,
                    custom_signatures: opts.custom_signatures.clone(),
                    max_results: 4000,
                    worker_threads: opts.worker_threads.max(1).min(8),
                };
                let c_rep = carver::carve_volume(&mut vol, &carve_cfg, &cancel, |pct_local, scanned, skipped, found| {
                    let global_pct = 68 + ((pct_local as u32 * 24) / 100) as u8;
                    emit(
                        &mut on_progress,
                        "carver",
                        global_pct,
                        total_bytes_scanned + scanned,
                        total_zero_skipped + skipped,
                        &items,
                        &format!("Carving signatures: {found} candidates, {skipped} zero TRIM blocks skipped"),
                        false,
                        false,
                        None,
                    );
                });
                total_bytes_scanned = total_bytes_scanned.saturating_add(c_rep.bytes_scanned);
                total_zero_skipped = total_zero_skipped.saturating_add(c_rep.zero_blocks_skipped);
                for it in c_rep.items {
                    push_unique(&mut items, &mut seen_ids, it);
                }
            }
        }
        Err(e) => {
            if opts.enable_mft_raw || opts.enable_carver {
                last_err = Some(e);
            }
        }
    }

    if wait_if_paused(&cancel, &pause) {
        let p = emit(&mut on_progress, "cancelled", 92, total_bytes_scanned, total_zero_skipped, &items, "Scan cancelled", true, true, last_err);
        return (items, p);
    }

    // Layer 7: TRIM-Immune App Artifacts & Windows Thumbcache Extractor
    if opts.enable_artifacts && !opts.is_image_file {
        emit(&mut on_progress, "artifacts", 94, total_bytes_scanned, total_zero_skipped, &items, "Scanning Office/Editor AutoRecover, Temp and Thumbcache...", false, false, None);
        let art_items = artifacts::scan_app_artifacts(&opts.drive_id, opts.drive_letter.as_deref(), 1500, &cancel);
        for it in art_items {
            push_unique(&mut items, &mut seen_ids, it);
        }
    }

    // Sort results: TRIM-immune & highest health first, then newest modified
    items.sort_by(|a, b| {
        b.source.is_trim_immune().cmp(&a.source.is_trim_immune())
            .then_with(|| b.health_pct.cmp(&a.health_pct))
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let msg = if let Some(ref e) = last_err {
        format!("Completed with {} items (raw volume notice: {e})", items.len())
    } else {
        format!("Scan completed: {} recoverable items found", items.len())
    };
    let final_prog = emit(
        &mut on_progress,
        "done",
        100,
        total_bytes_scanned,
        total_zero_skipped,
        &items,
        &msg,
        true,
        false,
        last_err,
    );
    (items, final_prog)
}
