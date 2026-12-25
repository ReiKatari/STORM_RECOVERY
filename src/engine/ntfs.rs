use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

use super::raw_io::{is_all_zero_fast, shannon_entropy, RawVolume};
use super::{
    categorize_extension, extract_extension, filetime_to_iso, make_item_id, DataRun, HealthStatus,
    RecoveredItem, RecoverySource,
};

#[derive(Debug, Clone)]
pub struct NtfsBootSector {
    pub bytes_per_sector: usize,
    pub sectors_per_cluster: usize,
    pub cluster_size: usize,
    pub total_sectors: u64,
    pub mft_lcn: u64,
    pub mft_mirr_lcn: u64,
    pub mft_record_size: usize,
    pub index_block_size: usize,
}

impl NtfsBootSector {
    pub fn parse(sector: &[u8]) -> Option<Self> {
        if sector.len() < 512 || &sector[3..11] != b"NTFS    " {
            return None;
        }
        let bps = u16::from_le_bytes([sector[11], sector[12]]) as usize;
        let spc = sector[13] as usize;
        if bps < 512 || !bps.is_power_of_two() || spc == 0 {
            return None;
        }
        let cluster_size = bps.checked_mul(spc)?;
        let total_sectors = u64::from_le_bytes(sector[40..48].try_into().ok()?);
        let mft_lcn = u64::from_le_bytes(sector[48..56].try_into().ok()?);
        let mft_mirr_lcn = u64::from_le_bytes(sector[56..64].try_into().ok()?);

        let raw_rec = sector[64] as i8;
        let mft_record_size = if raw_rec < 0 {
            1usize.checked_shl((-raw_rec) as u32)?
        } else {
            (raw_rec as usize).checked_mul(cluster_size)?
        };
        if !(512..=16384).contains(&mft_record_size) {
            return None;
        }

        let raw_idx = sector[68] as i8;
        let index_block_size = if raw_idx < 0 {
            1usize.checked_shl((-raw_idx) as u32).unwrap_or(4096)
        } else {
            (raw_idx as usize).saturating_mul(cluster_size)
        };

        Some(Self {
            bytes_per_sector: bps,
            sectors_per_cluster: spc,
            cluster_size,
            total_sectors,
            mft_lcn,
            mft_mirr_lcn,
            mft_record_size,
            index_block_size: index_block_size.max(512).min(65536),
        })
    }

    pub fn mft_start_byte(&self) -> u64 {
        self.mft_lcn.saturating_mul(self.cluster_size as u64)
    }
}

/// Validates and applies NTFS Update Sequence Array (USA) fixup to a FILE or INDX record.
pub fn apply_usa_fixup(record: &mut [u8], sector_size: usize) -> bool {
    if record.len() < 48 || sector_size < 512 {
        return false;
    }
    let usa_offset = u16::from_le_bytes([record[4], record[5]]) as usize;
    let usa_count = u16::from_le_bytes([record[6], record[7]]) as usize;
    if usa_count < 2 || usa_offset + usa_count * 2 > record.len() {
        return false;
    }
    let usn = [record[usa_offset], record[usa_offset + 1]];
    let num_sectors = usa_count - 1;
    for i in 0..num_sectors {
        let end = (i + 1) * sector_size;
        if end > record.len() {
            return false;
        }
        if record[end - 2] != usn[0] || record[end - 1] != usn[1] {
            return false;
        }
        let rep_idx = usa_offset + 2 + i * 2;
        record[end - 2] = record[rep_idx];
        record[end - 1] = record[rep_idx + 1];
    }
    true
}

/// Decodes NTFS non-resident data runs (signed delta LCN + unsigned cluster length).
pub fn decode_data_runs(bytes: &[u8]) -> Vec<DataRun> {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    let mut prev_lcn: i64 = 0;

    while pos < bytes.len() {
        let header = bytes[pos];
        if header == 0 {
            break;
        }
        pos += 1;
        let len_bytes = (header & 0x0F) as usize;
        let off_bytes = ((header >> 4) & 0x0F) as usize;
        if len_bytes == 0 || pos + len_bytes + off_bytes > bytes.len() {
            break;
        }

        let mut length: u64 = 0;
        for i in 0..len_bytes {
            length |= (bytes[pos + i] as u64) << (i * 8);
        }
        pos += len_bytes;

        if off_bytes == 0 {
            // Sparse (zero) run
            runs.push(DataRun { lcn: None, length });
        } else {
            let mut rel: i64 = 0;
            for i in 0..off_bytes {
                rel |= (bytes[pos + i] as i64) << (i * 8);
            }
            // Sign-extend if top bit set
            if off_bytes < 8 && (bytes[pos + off_bytes - 1] & 0x80) != 0 {
                rel |= -1i64 << (off_bytes * 8);
            }
            pos += off_bytes;
            let lcn = prev_lcn.saturating_add(rel);
            prev_lcn = lcn;
            if lcn >= 0 {
                runs.push(DataRun { lcn: Some(lcn), length });
            } else {
                runs.push(DataRun { lcn: None, length });
            }
        }
    }
    runs
}

/// Native Rust LZNT1 decompressor for NTFS-compressed files.
pub fn decompress_lznt1(input: &[u8], expected_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected_len.min(64 * 1024 * 1024));
    let mut pos = 0usize;
    while pos + 2 <= input.len() && out.len() < expected_len {
        let hdr = u16::from_le_bytes([input[pos], input[pos + 1]]);
        pos += 2;
        if hdr == 0 {
            break;
        }
        let chunk_len = ((hdr & 0x0FFF) as usize) + 1;
        let is_compressed = (hdr & 0x8000) != 0;
        let chunk_end = (pos + chunk_len).min(input.len());

        if !is_compressed {
            out.extend_from_slice(&input[pos..chunk_end]);
            pos = chunk_end;
            continue;
        }

        let chunk_out_start = out.len();
        while pos < chunk_end && out.len() < expected_len {
            let flags = input[pos];
            pos += 1;
            for bit in 0..8 {
                if pos >= chunk_end || out.len() >= expected_len {
                    break;
                }
                if (flags & (1 << bit)) == 0 {
                    out.push(input[pos]);
                    pos += 1;
                } else {
                    if pos + 2 > chunk_end {
                        pos = chunk_end;
                        break;
                    }
                    let token = u16::from_le_bytes([input[pos], input[pos + 1]]);
                    pos += 2;
                    let rel_pos = (out.len() - chunk_out_start) as isize;
                    let mut displacement_bits = 4u32;
                    let mut tmp = rel_pos.saturating_sub(1);
                    while tmp >= 0x10 {
                        displacement_bits += 1;
                        tmp >>= 1;
                    }
                    let len_mask = (1u16 << (16 - displacement_bits)) - 1;
                    let copy_len = ((token & len_mask) as usize) + 3;
                    let copy_dist = ((token >> (16 - displacement_bits)) as usize) + 1;
                    if copy_dist > out.len() {
                        break;
                    }
                    for _ in 0..copy_len {
                        let b = out[out.len() - copy_dist];
                        out.push(b);
                        if out.len() >= expected_len {
                            break;
                        }
                    }
                }
            }
        }
        pos = chunk_end;
    }
    out.truncate(expected_len);
    out
}

#[derive(Debug, Clone)]
struct ParsedMftRecord {
    id: u64,
    in_use: bool,
    is_dir: bool,
    parent_id: Option<u64>,
    name: String,
    created: Option<String>,
    modified: Option<String>,
    size: u64,
    resident: bool,
    resident_bytes: Option<Vec<u8>>,
    data_runs: Vec<DataRun>,
    compressed: bool,
    i30_slack_names: Vec<(u64, String, u64)>, // (mft_ref, filename, size)
}

fn decode_utf16le(slice: &[u8]) -> String {
    let mut u = Vec::with_capacity(slice.len() / 2);
    for ch in slice.chunks_exact(2) {
        u.push(u16::from_le_bytes([ch[0], ch[1]]));
    }
    String::from_utf16_lossy(&u)
}

/// Extract deleted filename leftovers hidden in `$I30` slack space after the active index entries.
fn scan_index_slack_entries(buf: &[u8]) -> Vec<(u64, String, u64)> {
    let mut found = Vec::new();
    let mut pos = 0usize;
    // Walk active entries first to reach slack space
    while pos + 16 <= buf.len() {
        let entry_len = u16::from_le_bytes([buf[pos + 8], buf[pos + 9]]) as usize;
        let flags = u32::from_le_bytes(buf[pos + 12..pos + 16].try_into().unwrap_or([0; 4]));
        if entry_len < 16 || pos + entry_len > buf.len() {
            break;
        }
        pos += entry_len;
        if (flags & 0x02) != 0 {
            // Reached LAST_ENTRY marker -> everything after `pos` is un-TRIMmed slack!
            break;
        }
    }
    // Scan slack for plausible FILE_NAME structures (parent ref 6 bytes + timestamps + len + name)
    while pos + 82 <= buf.len() {
        let mft_ref_raw = u64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap_or([0; 8]));
        let mft_id = mft_ref_raw & 0x0000_FFFF_FFFF_FFFF;
        let key_len = u16::from_le_bytes([buf[pos + 10], buf[pos + 11]]) as usize;
        if mft_id > 15 && key_len >= 68 && pos + 16 + key_len <= buf.len() {
            let fn_buf = &buf[pos + 16..pos + 16 + key_len];
            let name_len = fn_buf[64] as usize;
            let ns = fn_buf[65];
            if name_len >= 2 && name_len <= 200 && ns <= 3 && 66 + name_len * 2 <= fn_buf.len() {
                let real_size = u64::from_le_bytes(fn_buf[48..56].try_into().unwrap_or([0; 8]));
                let nm = decode_utf16le(&fn_buf[66..66 + name_len * 2]);
                if nm.chars().all(|c| !c.is_control() && c != '\0')
                    && !nm.starts_with('$')
                    && nm != "."
                    && nm.len() >= 2
                {
                    found.push((mft_id, nm, real_size));
                    pos += (16 + key_len).max(16);
                    continue;
                }
            }
        }
        pos += 8;
    }
    found
}

fn parse_mft_record(record_id: u64, raw: &[u8], sector_size: usize) -> Option<ParsedMftRecord> {
    if raw.len() < 48 || &raw[0..4] != b"FILE" {
        return None;
    }
    let mut rec = raw.to_vec();
    if !apply_usa_fixup(&mut rec, sector_size) {
        // Still attempt best-effort parse if header is intact
    }

    let first_attr = u16::from_le_bytes([rec[20], rec[21]]) as usize;
    let flags = u16::from_le_bytes([rec[22], rec[23]]);
    let in_use = (flags & 0x01) != 0;
    let is_dir = (flags & 0x02) != 0;
    if first_attr < 42 || first_attr >= rec.len() {
        return None;
    }

    let mut parent_id: Option<u64> = None;
    let mut best_name = String::new();
    let mut best_ns: u8 = 255;
    let mut created: Option<String> = None;
    let mut modified: Option<String> = None;
    let mut size: u64 = 0;
    let mut resident = false;
    let mut resident_bytes: Option<Vec<u8>> = None;
    let mut data_runs: Vec<DataRun> = Vec::new();
    let mut compressed = false;
    let mut i30_slack_names = Vec::new();

    let mut off = first_attr;
    while off + 16 <= rec.len() {
        let attr_type = u32::from_le_bytes(rec[off..off + 4].try_into().ok()?);
        if attr_type == 0xFFFF_FFFF || attr_type == 0 {
            break;
        }
        let attr_len = u32::from_le_bytes(rec[off + 4..off + 8].try_into().ok()?) as usize;
        if attr_len < 16 || off + attr_len > rec.len() {
            break;
        }
        let non_res = rec[off + 8] != 0;
        let name_len = rec[off + 9] as usize;
        let attr_flags = u16::from_le_bytes([rec[off + 12], rec[off + 13]]);
        let attr_slice = &rec[off..off + attr_len];

        match attr_type {
            0x10 if !non_res && attr_len >= 24 => {
                // $STANDARD_INFORMATION
                let val_off = u16::from_le_bytes([attr_slice[20], attr_slice[21]]) as usize;
                let val_len = u32::from_le_bytes(attr_slice[16..20].try_into().unwrap_or([0; 4])) as usize;
                if val_off + val_len <= attr_len && val_len >= 16 {
                    let v = &attr_slice[val_off..val_off + val_len];
                    created = filetime_to_iso(u64::from_le_bytes(v[0..8].try_into().unwrap_or([0; 8])));
                    modified = filetime_to_iso(u64::from_le_bytes(v[8..16].try_into().unwrap_or([0; 8])));
                }
            }
            0x30 if !non_res && attr_len >= 24 => {
                // $FILE_NAME
                let val_off = u16::from_le_bytes([attr_slice[20], attr_slice[21]]) as usize;
                let val_len = u32::from_le_bytes(attr_slice[16..20].try_into().unwrap_or([0; 4])) as usize;
                if val_off + val_len <= attr_len && val_len >= 66 {
                    let v = &attr_slice[val_off..val_off + val_len];
                    let p_ref = u64::from_le_bytes(v[0..8].try_into().unwrap_or([0; 8])) & 0x0000_FFFF_FFFF_FFFF;
                    let fn_len = v[64] as usize;
                    let ns = v[65];
                    if 66 + fn_len * 2 <= v.len() {
                        let nm = decode_utf16le(&v[66..66 + fn_len * 2]);
                        // Prefer Win32 (1) or Win32&DOS (3) or POSIX (0) over DOS-only 8.3 (2)
                        let prio = match ns { 3 => 0, 1 => 1, 0 => 2, _ => 3 };
                        if prio < best_ns || best_name.is_empty() {
                            best_ns = prio;
                            best_name = nm;
                            parent_id = Some(p_ref);
                        }
                        if size == 0 {
                            let fn_real = u64::from_le_bytes(v[48..56].try_into().unwrap_or([0; 8]));
                            if fn_real > 0 {
                                size = fn_real;
                            }
                        }
                    }
                }
            }
            0x80 if name_len == 0 => {
                // Unnamed primary $DATA stream
                if !non_res && attr_len >= 24 {
                    let val_len = u32::from_le_bytes(attr_slice[16..20].try_into().unwrap_or([0; 4])) as usize;
                    let val_off = u16::from_le_bytes([attr_slice[20], attr_slice[21]]) as usize;
                    if val_off + val_len <= attr_len {
                        resident = true;
                        size = val_len as u64;
                        if !in_use && val_len > 0 {
                            resident_bytes = Some(attr_slice[val_off..val_off + val_len].to_vec());
                        }
                    }
                } else if non_res && attr_len >= 64 {
                    let runs_off = u16::from_le_bytes([attr_slice[32], attr_slice[33]]) as usize;
                    let real_size = u64::from_le_bytes(attr_slice[48..56].try_into().unwrap_or([0; 8]));
                    size = real_size;
                    resident = false;
                    compressed = (attr_flags & 0x0001) != 0;
                    if runs_off < attr_len {
                        data_runs = decode_data_runs(&attr_slice[runs_off..]);
                    }
                }
            }
            0x90 if in_use && is_dir && !non_res && attr_len >= 40 => {
                // $INDEX_ROOT ($I30) slack inside live directory!
                let val_off = u16::from_le_bytes([attr_slice[20], attr_slice[21]]) as usize;
                let val_len = u32::from_le_bytes(attr_slice[16..20].try_into().unwrap_or([0; 4])) as usize;
                if val_off + val_len <= attr_len && val_len > 32 {
                    let idx_root = &attr_slice[val_off..val_off + val_len];
                    let hdr_off = 16usize;
                    let entries_off = u32::from_le_bytes(idx_root[hdr_off..hdr_off + 4].try_into().unwrap_or([0; 4])) as usize;
                    let start = hdr_off + entries_off;
                    if start < idx_root.len() {
                        i30_slack_names.extend(scan_index_slack_entries(&idx_root[start..]));
                    }
                }
            }
            _ => {}
        }
        off += attr_len;
    }

    if best_name.is_empty() && i30_slack_names.is_empty() {
        return None;
    }

    Some(ParsedMftRecord {
        id: record_id,
        in_use,
        is_dir,
        parent_id,
        name: best_name,
        created,
        modified,
        size,
        resident,
        resident_bytes,
        data_runs,
        compressed,
        i30_slack_names,
    })
}

fn check_bitmap_cluster(bitmap: &[u8], lcn: u64) -> bool {
    let byte_idx = (lcn / 8) as usize;
    let bit = (lcn % 8) as u8;
    if byte_idx >= bitmap.len() {
        return false;
    }
    (bitmap[byte_idx] & (1 << bit)) != 0
}

fn read_runs_bytes(vol: &mut RawVolume, runs: &[DataRun], cluster_size: usize, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(max_bytes.min(16 * 1024 * 1024));
    for r in runs {
        if out.len() >= max_bytes {
            break;
        }
        let run_bytes = (r.length as usize).saturating_mul(cluster_size);
        let want = run_bytes.min(max_bytes - out.len());
        if let Some(lcn) = r.lcn {
            let off = (lcn as u64).saturating_mul(cluster_size as u64);
            if let Ok(chunk) = vol.read_vec(off, want) {
                out.extend_from_slice(&chunk);
            } else {
                break;
            }
        } else {
            out.resize(out.len() + want, 0);
        }
    }
    out
}

pub struct NtfsScanReport {
    pub items: Vec<RecoveredItem>,
    pub bitmap: Option<Vec<u8>>,
    pub cluster_size: u32,
    pub bytes_read: u64,
    pub zero_blocks_skipped: u64,
}

fn build_full_path(
    drive_id: &str,
    rec_id: u64,
    name: &str,
    parent_id: Option<u64>,
    dir_map: &HashMap<u64, (String, Option<u64>)>,
) -> (String, String) {
    let mut parts = Vec::new();
    let mut cur = parent_id;
    let mut hops = 0usize;
    while let Some(pid) = cur {
        if pid == 5 || pid == rec_id || hops > 32 {
            break;
        }
        if let Some((pname, next_p)) = dir_map.get(&pid) {
            if !pname.is_empty() && pname != "." {
                parts.push(pname.clone());
            }
            cur = *next_p;
        } else {
            parts.push(format!("[OrphanDir_{pid}]"));
            break;
        }
        hops += 1;
    }
    parts.reverse();
    let root = format!(r"{drive_id}\");
    let parent_path = if parts.is_empty() {
        root.clone()
    } else {
        format!("{root}{}", parts.join("\\"))
    };
    let full_path = if parent_path.ends_with('\\') {
        format!("{parent_path}{name}")
    } else {
        format!("{parent_path}\\{name}")
    };
    (parent_path, full_path)
}

/// Full raw NTFS scanner:
/// 1) Parses fragmented `$MFT` extents
/// 2) Loads `$Bitmap` (Record 6) to detect overwritten clusters
/// 3) Recovers Resident deleted files (100% TRIM-immune!)
/// 4) Classifies Non-Resident deleted files (Intact vs Partial vs Overwritten vs TRIM-Zeroed DZAT)
/// 5) Scans `$I30` slack entries inside allocated directories
/// 6) Scans `$LogFile` (Record 2) for un-TRIMmed resident FILE record snapshots
#[allow(clippy::too_many_arguments)]
pub fn scan_ntfs_volume<F>(
    vol: &mut RawVolume,
    drive_id: &str,
    target_subdir: Option<&str>,
    enable_journal_i30: bool,
    max_records: usize,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<NtfsScanReport, String>
where
    F: FnMut(u8, u64, usize),
{
    let boot_bytes = vol.read_vec(0, 512)?;
    let boot = NtfsBootSector::parse(&boot_bytes)
        .ok_or_else(|| "Volume boot sector does not contain a valid NTFS signature".to_string())?;

    let rec_sz = boot.mft_record_size;
    let clu_sz = boot.cluster_size;
    let sec_sz = boot.bytes_per_sector;
    let mut bytes_read = 512u64;
    let mut zero_skipped = 0u64;

    // Read MFT Record 0 ($MFT itself) to get full extent map across fragmented C: drives
    let mft0_raw = vol.read_vec(boot.mft_start_byte(), rec_sz)?;
    bytes_read += mft0_raw.len() as u64;
    let mft0 = parse_mft_record(0, &mft0_raw, sec_sz);
    let mft_runs = mft0
        .as_ref()
        .map(|r| r.data_runs.clone())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| vec![DataRun { lcn: Some(boot.mft_lcn as i64), length: 64 }]);

    let mut parsed_records: Vec<ParsedMftRecord> = Vec::new();
    let mut dir_map: HashMap<u64, (String, Option<u64>)> = HashMap::new();
    let mut bitmap: Option<Vec<u8>> = None;
    let mut logfile_runs: Vec<DataRun> = Vec::new();
    let mut live_ids: std::collections::HashSet<u64> = std::collections::HashSet::new();

    let total_mft_clusters: u64 = mft_runs.iter().map(|r| r.length).sum();
    let max_mft_bytes = (max_records as u64).saturating_mul(rec_sz as u64);
    let total_mft_bytes = total_mft_clusters.saturating_mul(clu_sz as u64).min(max_mft_bytes);

    let mut rec_index = 0u64;
    let mut mft_bytes_done = 0u64;
    let chunk_recs = (4 * 1024 * 1024 / rec_sz).max(64);
    let chunk_bytes = chunk_recs * rec_sz;
    let mut deleted_count = 0usize;

    'runs: for run in &mft_runs {
        let Some(lcn) = run.lcn else {
            continue;
        };
        let run_start = (lcn as u64).saturating_mul(clu_sz as u64);
        let run_len = run.length.saturating_mul(clu_sz as u64);
        let mut run_off = 0u64;
        while run_off < run_len {
            if cancel.load(Ordering::Relaxed) || rec_index as usize >= max_records {
                break 'runs;
            }
            let want = (run_len - run_off).min(chunk_bytes as u64) as usize;
            let buf = match vol.read_vec(run_start + run_off, want) {
                Ok(b) => b,
                Err(_) => break,
            };
            bytes_read += buf.len() as u64;
            mft_bytes_done += buf.len() as u64;
            run_off += buf.len() as u64;

            for raw_rec in buf.chunks_exact(rec_sz) {
                let id = rec_index;
                rec_index += 1;
                if is_all_zero_fast(raw_rec) {
                    zero_skipped += 1;
                    continue;
                }
                if let Some(p) = parse_mft_record(id, raw_rec, sec_sz) {
                    if id == 6 && !p.data_runs.is_empty() {
                        // Load up to 16 MB of $Bitmap for cluster overwrite checking
                        let bm = read_runs_bytes(vol, &p.data_runs, clu_sz, 16 * 1024 * 1024);
                        bytes_read += bm.len() as u64;
                        bitmap = Some(bm);
                    }
                    if id == 2 && !p.data_runs.is_empty() {
                        logfile_runs = p.data_runs.clone();
                    }
                    if p.in_use {
                        live_ids.insert(id);
                    }
                    if p.is_dir && !p.name.is_empty() {
                        dir_map.insert(id, (p.name.clone(), p.parent_id));
                    }
                    if !p.in_use && !p.name.is_empty() && !p.name.starts_with('$') {
                        deleted_count += 1;
                    }
                    parsed_records.push(p);
                }
            }

            let pct = if total_mft_bytes > 0 {
                ((mft_bytes_done.saturating_mul(100)) / total_mft_bytes).min(99) as u8
            } else {
                50
            };
            on_progress(pct, bytes_read, deleted_count);
        }
    }

    let filter_norm = target_subdir
        .map(|s| s.trim().trim_end_matches('\\').to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut items: Vec<RecoveredItem> = Vec::new();
    let mut i30_candidates: Vec<(u64, String, u64, String)> = Vec::new();

    for rec in &parsed_records {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // Harvest $I30 slack candidates from live directories
        if enable_journal_i30 && rec.in_use && rec.is_dir && !rec.i30_slack_names.is_empty() {
            let (_, dir_full) = build_full_path(drive_id, rec.id, &rec.name, rec.parent_id, &dir_map);
            for (mref, nm, sz) in &rec.i30_slack_names {
                if !live_ids.contains(mref) {
                    i30_candidates.push((*mref, nm.clone(), *sz, dir_full.clone()));
                }
            }
        }

        if rec.in_use || rec.name.is_empty() || rec.name.starts_with('$') {
            continue;
        }
        let (parent_path, full_path) = build_full_path(drive_id, rec.id, &rec.name, rec.parent_id, &dir_map);
        if let Some(ref flt) = filter_norm {
            if !full_path.to_ascii_lowercase().starts_with(flt) {
                continue;
            }
        }
        let ext = if rec.is_dir { String::new() } else { extract_extension(&rec.name) };

        if rec.is_dir {
            items.push(RecoveredItem {
                id: make_item_id(RecoverySource::NtfsMftResident, drive_id, &format!("mft_dir_{}", rec.id)),
                name: rec.name.clone(),
                full_path,
                parent_path,
                ext: String::new(),
                category: "folders".to_string(),
                size: 0,
                is_dir: true,
                created: rec.created.clone(),
                modified: rec.modified.clone(),
                deleted_at: rec.modified.clone(),
                source: RecoverySource::NtfsMftResident,
                health: HealthStatus::Excellent,
                health_pct: 100,
                trim_status: "immune_resident".to_string(),
                resident: true,
                mft_record: Some(rec.id),
                data_runs: Vec::new(),
                cluster_size: clu_sz as u32,
                source_drive: drive_id.to_string(),
                physical_offset: None,
                vss_path: None,
                real_source_path: None,
                resident_bytes_b64: None,
                compressed: false,
                notes: format!("Deleted NTFS folder (MFT #{})", rec.id),
            });
            continue;
        }

        if rec.resident {
            // 100% TRIM-IMMUNE resident payload living right inside $MFT!
            let b64 = rec.resident_bytes.as_ref().map(|b| B64.encode(b));
            items.push(RecoveredItem {
                id: make_item_id(RecoverySource::NtfsMftResident, drive_id, &format!("mft_res_{}", rec.id)),
                name: rec.name.clone(),
                full_path,
                parent_path,
                ext: ext.clone(),
                category: categorize_extension(&ext).to_string(),
                size: rec.size,
                is_dir: false,
                created: rec.created.clone(),
                modified: rec.modified.clone(),
                deleted_at: rec.modified.clone(),
                source: RecoverySource::NtfsMftResident,
                health: HealthStatus::Excellent,
                health_pct: 100,
                trim_status: "immune_resident".to_string(),
                resident: true,
                mft_record: Some(rec.id),
                data_runs: Vec::new(),
                cluster_size: clu_sz as u32,
                source_drive: drive_id.to_string(),
                physical_offset: None,
                vss_path: None,
                real_source_path: None,
                resident_bytes_b64: b64,
                compressed: false,
                notes: format!("TRIM-immune resident file stored directly inside NTFS MFT #{}", rec.id),
            });
        } else {
            // Non-resident: check $Bitmap overlap AND probe first cluster for NVMe TRIM DZAT zeros
            let mut total_clu = 0u64;
            let mut allocated_clu = 0u64;
            if let Some(ref bm) = bitmap {
                for r in &rec.data_runs {
                    if let Some(lcn) = r.lcn {
                        let sample_lim = r.length.min(512);
                        total_clu += sample_lim;
                        for k in 0..sample_lim {
                            if check_bitmap_cluster(bm, (lcn as u64) + k) {
                                allocated_clu += 1;
                            }
                        }
                    }
                }
            }

            let mut is_trim_zeroed = false;
            let mut first_sample_ent = 0.0f32;
            if let Some(first_lcn) = rec.data_runs.iter().find_map(|r| r.lcn) {
                let probe_len = (rec.size as usize).min(clu_sz.min(8192)).max(1);
                let byte_off = (first_lcn as u64).saturating_mul(clu_sz as u64);
                if let Ok(sample) = vol.read_vec(byte_off, probe_len) {
                    if !sample.is_empty() && rec.size > 0 {
                        if is_all_zero_fast(&sample) {
                            is_trim_zeroed = true;
                        } else {
                            first_sample_ent = shannon_entropy(&sample);
                        }
                    }
                }
            } else if rec.size > 0 {
                is_trim_zeroed = true;
            }

            let (health, health_pct, trim_status, note) = if is_trim_zeroed {
                (
                    HealthStatus::TrimZeroed,
                    0u8,
                    "trimmed_zeroed".to_string(),
                    format!("NVMe TRIM (DZAT) zeroed clusters on MFT #{} (check VSS/Recycle/LogFile)", rec.id),
                )
            } else if total_clu > 0 && allocated_clu == total_clu {
                (
                    HealthStatus::Overwritten,
                    12u8,
                    "overwritten".to_string(),
                    format!("Clusters reallocated to another file (MFT #{})", rec.id),
                )
            } else if total_clu > 0 && allocated_clu > 0 {
                let free_pct = (((total_clu - allocated_clu) * 90) / total_clu).clamp(20, 89) as u8;
                (
                    HealthStatus::Partial,
                    free_pct,
                    "partial_overlap".to_string(),
                    format!("Partial cluster reuse ({allocated_clu}/{total_clu} clusters reused, MFT #{})", rec.id),
                )
            } else {
                let pct = if first_sample_ent > 0.1 { 98 } else { 85 };
                (
                    HealthStatus::Excellent,
                    pct,
                    "intact_untrimmed".to_string(),
                    format!("Unallocated intact clusters ready for recovery (MFT #{}, entropy {:.2})", rec.id, first_sample_ent),
                )
            };

            items.push(RecoveredItem {
                id: make_item_id(RecoverySource::NtfsMftNonResident, drive_id, &format!("mft_nr_{}", rec.id)),
                name: rec.name.clone(),
                full_path,
                parent_path,
                ext: ext.clone(),
                category: categorize_extension(&ext).to_string(),
                size: rec.size,
                is_dir: false,
                created: rec.created.clone(),
                modified: rec.modified.clone(),
                deleted_at: rec.modified.clone(),
                source: RecoverySource::NtfsMftNonResident,
                health,
                health_pct,
                trim_status,
                resident: false,
                mft_record: Some(rec.id),
                data_runs: rec.data_runs.clone(),
                cluster_size: clu_sz as u32,
                source_drive: drive_id.to_string(),
                physical_offset: rec.data_runs.iter().find_map(|r| r.lcn).map(|l| (l as u64) * clu_sz as u64),
                vss_path: None,
                real_source_path: None,
                resident_bytes_b64: None,
                compressed: rec.compressed,
                notes: note,
            });
        }
    }

    // Add $I30 slack findings (filenames preserved inside directory B-tree slack after MFT reuse)
    let mut seen_i30 = std::collections::HashSet::new();
    for (mref, nm, sz, dir_full) in i30_candidates {
        let key = format!("{dir_full}\\{nm}").to_ascii_lowercase();
        if !seen_i30.insert(key) {
            continue;
        }
        let full = if dir_full.ends_with('\\') {
            format!("{dir_full}{nm}")
        } else {
            format!("{dir_full}\\{nm}")
        };
        let ext = extract_extension(&nm);
        items.push(RecoveredItem {
            id: make_item_id(RecoverySource::NtfsI30Slack, drive_id, &format!("i30_{mref}_{nm}")),
            name: nm,
            full_path: full,
            parent_path: dir_full,
            ext: ext.clone(),
            category: categorize_extension(&ext).to_string(),
            size: sz,
            is_dir: false,
            created: None,
            modified: None,
            deleted_at: None,
            source: RecoverySource::NtfsI30Slack,
            health: HealthStatus::Partial,
            health_pct: 45,
            trim_status: "immune_i30_slack".to_string(),
            resident: false,
            mft_record: Some(mref),
            data_runs: Vec::new(),
            cluster_size: clu_sz as u32,
            source_drive: drive_id.to_string(),
            physical_offset: None,
            vss_path: None,
            real_source_path: None,
            resident_bytes_b64: None,
            compressed: false,
            notes: format!("Filename & size recovered from un-TRIMmed NTFS $I30 slack (ref #{mref})"),
        });
    }

    // Scan $LogFile (Record 2) RCRD pages for embedded resident FILE snapshots
    if enable_journal_i30 && !logfile_runs.is_empty() && !cancel.load(Ordering::Relaxed) {
        let log_items = super::ntfs_journal::scan_logfile_records(vol, &logfile_runs, clu_sz, sec_sz, drive_id, &live_ids, cancel);
        items.extend(log_items);
    }

    on_progress(100, bytes_read, items.len());
    Ok(NtfsScanReport {
        items,
        bitmap,
        cluster_size: clu_sz as u32,
        bytes_read,
        zero_blocks_skipped: zero_skipped,
    })
}

/// Extract exact file bytes for any NTFS item (resident or non-resident + LZNT1 decompression).
pub fn read_ntfs_item_bytes(vol: &mut RawVolume, item: &RecoveredItem, max_bytes: Option<usize>) -> Result<Vec<u8>, String> {
    if let Some(ref b64) = item.resident_bytes_b64 {
        let data = B64.decode(b64).map_err(|e| format!("Resident base64 decode error: {e}"))?;
        let lim = max_bytes.unwrap_or(data.len()).min(data.len());
        return Ok(data[..lim].to_vec());
    }
    if item.data_runs.is_empty() {
        return Err("No NTFS data runs available for this record".to_string());
    }
    let want = max_bytes
        .map(|m| m.min(item.size as usize))
        .unwrap_or(item.size as usize)
        .min(512 * 1024 * 1024);
    let clu_sz = item.cluster_size.max(512) as usize;
    let raw = read_runs_bytes(vol, &item.data_runs, clu_sz, if item.compressed { want.saturating_mul(2) } else { want });
    if item.compressed {
        Ok(decompress_lznt1(&raw, want))
    } else {
        Ok(raw)
    }
}
