use std::sync::atomic::{AtomicBool, Ordering};

use super::raw_io::RawVolume;
use super::{
    categorize_extension, extract_extension, make_item_id, DataRun, HealthStatus, RecoveredItem,
    RecoverySource,
};

/// Detects filesystem type from boot sector / superblock magic bytes (used for disk images).
pub fn detect_fs_type(vol: &mut RawVolume) -> Option<String> {
    let hdr = vol.read_vec(0, 4096).ok()?;
    if hdr.len() >= 11 && &hdr[3..11] == b"NTFS    " {
        return Some("NTFS".to_string());
    }
    if hdr.len() >= 11 && &hdr[3..11] == b"EXFAT   " {
        return Some("exFAT".to_string());
    }
    if hdr.len() >= 7 && &hdr[3..7] == b"ReFS" {
        return Some("ReFS".to_string());
    }
    if hdr.len() >= 90 && &hdr[82..90] == b"FAT32   " {
        return Some("FAT32".to_string());
    }
    if hdr.len() >= 62 && (&hdr[54..62] == b"FAT16   " || &hdr[54..62] == b"FAT12   ") {
        return Some(String::from_utf8_lossy(&hdr[54..62]).trim().to_string());
    }
    // ext2/3/4 superblock magic 0xEF53 at offset 1024 + 56 = 1080
    if hdr.len() >= 1082 && u16::from_le_bytes([hdr[1080], hdr[1081]]) == 0xEF53 {
        let incompat = if hdr.len() >= 1124 {
            u32::from_le_bytes(hdr[1120..1124].try_into().unwrap_or([0; 4]))
        } else {
            0
        };
        if (incompat & 0x0040) != 0 {
            return Some("ext4".to_string());
        }
        return Some("ext2/3".to_string());
    }
    None
}

// ======================= FAT12 / FAT16 / FAT32 =======================

fn parse_fat_lfn_chunk(entry: &[u8]) -> String {
    let mut u = Vec::with_capacity(13);
    for &(off, count) in &[(1usize, 5usize), (14, 6), (28, 2)] {
        for i in 0..count {
            let v = u16::from_le_bytes([entry[off + i * 2], entry[off + i * 2 + 1]]);
            if v == 0x0000 || v == 0xFFFF {
                return String::from_utf16_lossy(&u);
            }
            u.push(v);
        }
    }
    String::from_utf16_lossy(&u)
}

fn parse_fat_short_name(entry: &[u8]) -> String {
    let mut base_bytes = entry[0..8].to_vec();
    if base_bytes[0] == 0xE5 {
        base_bytes[0] = b'_';
    }
    let base = String::from_utf8_lossy(&base_bytes).trim_end().to_string();
    let ext = String::from_utf8_lossy(&entry[8..11]).trim_end().to_string();
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

pub fn scan_fat_volume(
    vol: &mut RawVolume,
    drive_id: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<RecoveredItem>, u64), String> {
    let boot = vol.read_vec(0, 512)?;
    if boot.len() < 512 {
        return Err("FAT boot sector truncated".to_string());
    }
    let bps = u16::from_le_bytes([boot[11], boot[12]]) as u64;
    let spc = boot[13] as u64;
    let reserved = u16::from_le_bytes([boot[14], boot[15]]) as u64;
    let num_fats = boot[16] as u64;
    let root_entries = u16::from_le_bytes([boot[17], boot[18]]) as u64;
    let fat_sz16 = u16::from_le_bytes([boot[22], boot[23]]) as u64;
    let fat_sz32 = u32::from_le_bytes(boot[36..40].try_into().unwrap_or([0; 4])) as u64;
    let fat_sz = if fat_sz16 != 0 { fat_sz16 } else { fat_sz32 };
    if bps < 512 || spc == 0 || fat_sz == 0 {
        return Err("Invalid FAT BPB geometry".to_string());
    }
    let is_fat32 = fat_sz16 == 0 && root_entries == 0;
    let cluster_size = (bps * spc) as usize;
    let root_dir_sectors = ((root_entries * 32) + (bps - 1)) / bps;
    let first_data_sector = reserved + (num_fats * fat_sz) + root_dir_sectors;
    let data_start = first_data_sector * bps;

    let mut out = Vec::new();
    let mut bytes_read = 512u64;

    let dir_bytes = if is_fat32 {
        let root_clu = u32::from_le_bytes(boot[44..48].try_into().unwrap_or([2, 0, 0, 0])) as u64;
        let off = data_start + root_clu.saturating_sub(2) * (cluster_size as u64);
        vol.read_vec(off, cluster_size * 4).unwrap_or_default()
    } else {
        let root_off = (reserved + num_fats * fat_sz) * bps;
        vol.read_vec(root_off, (root_dir_sectors * bps) as usize).unwrap_or_default()
    };
    bytes_read += dir_bytes.len() as u64;

    let mut lfn_parts: Vec<String> = Vec::new();
    for entry in dir_bytes.chunks_exact(32) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let first = entry[0];
        if first == 0x00 {
            break;
        }
        let attr = entry[11];
        if attr == 0x0F {
            // Long File Name entry (deleted LFN also starts with 0xE5)
            lfn_parts.push(parse_fat_lfn_chunk(entry));
            continue;
        }
        if (attr & 0x08) != 0 {
            lfn_parts.clear();
            continue; // Volume label
        }
        let is_deleted = first == 0xE5;
        let name = if !lfn_parts.is_empty() {
            lfn_parts.reverse();
            let joined = lfn_parts.join("").trim().to_string();
            lfn_parts.clear();
            if joined.is_empty() { parse_fat_short_name(entry) } else { joined }
        } else {
            parse_fat_short_name(entry)
        };

        if is_deleted && name != "." && name != ".." {
            let is_dir = (attr & 0x10) != 0;
            let clu_hi = if is_fat32 { u16::from_le_bytes([entry[20], entry[21]]) as u64 } else { 0 };
            let clu_lo = u16::from_le_bytes([entry[26], entry[27]]) as u64;
            let start_clu = (clu_hi << 16) | clu_lo;
            let size = u32::from_le_bytes(entry[28..32].try_into().unwrap_or([0; 4])) as u64;
            let num_clu = if size == 0 { 0 } else { size.div_ceil(cluster_size as u64) };
            let phys_off = if start_clu >= 2 {
                Some(data_start + (start_clu - 2) * (cluster_size as u64))
            } else {
                None
            };
            let ext = if is_dir { String::new() } else { extract_extension(&name) };
            let data_runs = if start_clu >= 2 && num_clu > 0 {
                let lcn = (first_data_sector + (start_clu - 2) * spc) as i64;
                vec![DataRun { lcn: Some(lcn), length: num_clu }]
            } else {
                Vec::new()
            };

            out.push(RecoveredItem {
                id: make_item_id(RecoverySource::FatDeleted, drive_id, &format!("fat_{start_clu}_{name}")),
                name: name.clone(),
                full_path: format!(r"{drive_id}\{name}"),
                parent_path: format!(r"{drive_id}\"),
                ext: ext.clone(),
                category: if is_dir { "folders".to_string() } else { categorize_extension(&ext).to_string() },
                size,
                is_dir,
                created: None,
                modified: None,
                deleted_at: None,
                source: RecoverySource::FatDeleted,
                health: if phys_off.is_some() { HealthStatus::Good } else { HealthStatus::Partial },
                health_pct: if phys_off.is_some() { 88 } else { 40 },
                trim_status: "fat_contiguous".to_string(),
                resident: false,
                mft_record: None,
                data_runs,
                cluster_size: bps as u32, // DataRun LCN is in sector units when paired with bps
                source_drive: drive_id.to_string(),
                physical_offset: phys_off,
                vss_path: None,
                real_source_path: None,
                resident_bytes_b64: None,
                compressed: false,
                notes: format!("Deleted FAT directory entry (start cluster {start_clu})"),
            });
        }
    }
    Ok((out, bytes_read))
}

// ======================= exFAT =======================

pub fn scan_exfat_volume(
    vol: &mut RawVolume,
    drive_id: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<RecoveredItem>, u64), String> {
    let boot = vol.read_vec(0, 512)?;
    if boot.len() < 512 || &boot[3..11] != b"EXFAT   " {
        return Err("Not a valid exFAT boot sector".to_string());
    }
    let cluster_heap_offset = u32::from_le_bytes(boot[88..92].try_into().unwrap_or([0; 4])) as u64;
    let first_cluster_of_root = u32::from_le_bytes(boot[96..100].try_into().unwrap_or([0; 4])) as u64;
    let bps_shift = boot[108] as u32;
    let spc_shift = boot[109] as u32;
    if !(9..=12).contains(&bps_shift) || spc_shift > 25 {
        return Err("Invalid exFAT sector/cluster shifts".to_string());
    }
    let bps = 1u64 << bps_shift;
    let spc = 1u64 << spc_shift;
    let cluster_size = (bps * spc) as usize;
    let heap_byte_off = cluster_heap_offset * bps;
    let root_off = heap_byte_off + first_cluster_of_root.saturating_sub(2) * (cluster_size as u64);

    let buf = vol.read_vec(root_off, cluster_size.min(1024 * 1024) * 2)?;
    let bytes_read = 512 + buf.len() as u64;
    let mut out = Vec::new();
    let entries: Vec<&[u8]> = buf.chunks_exact(32).collect();
    let mut i = 0usize;
    while i < entries.len() && !cancel.load(Ordering::Relaxed) {
        let e = entries[i];
        let etype = e[0];
        if etype == 0x00 {
            break;
        }
        // Deleted File Directory Entry has type 0x05 (active is 0x85)
        if etype == 0x05 {
            let sec_count = e[1] as usize;
            let file_attrs = u16::from_le_bytes([e[4], e[5]]);
            let is_dir = (file_attrs & 0x10) != 0;
            if sec_count >= 2 && i + sec_count < entries.len() {
                let mut stream_data_len = 0u64;
                let mut first_clu = 0u64;
                let mut name_units = Vec::new();
                for j in 1..=sec_count {
                    let se = entries[i + j];
                    if se[0] == 0x40 {
                        // Deleted Stream Extension
                        first_clu = u32::from_le_bytes(se[20..24].try_into().unwrap_or([0; 4])) as u64;
                        stream_data_len = u64::from_le_bytes(se[24..32].try_into().unwrap_or([0; 8]));
                    } else if se[0] == 0x41 {
                        // Deleted File Name Extension
                        for ch in se[2..32].chunks_exact(2) {
                            let u = u16::from_le_bytes([ch[0], ch[1]]);
                            if u != 0 {
                                name_units.push(u);
                            }
                        }
                    }
                }
                let name = String::from_utf16_lossy(&name_units).trim().to_string();
                if !name.is_empty() {
                    let ext = if is_dir { String::new() } else { extract_extension(&name) };
                    let phys_off = if first_clu >= 2 {
                        Some(heap_byte_off + (first_clu - 2) * (cluster_size as u64))
                    } else {
                        None
                    };
                    let num_clu = if stream_data_len == 0 { 0 } else { stream_data_len.div_ceil(cluster_size as u64) };
                    let runs = if first_clu >= 2 && num_clu > 0 {
                        let start_sec = (cluster_heap_offset + (first_clu - 2) * spc) as i64;
                        vec![DataRun { lcn: Some(start_sec), length: num_clu * spc }]
                    } else {
                        Vec::new()
                    };
                    out.push(RecoveredItem {
                        id: make_item_id(RecoverySource::ExFatDeleted, drive_id, &format!("exfat_{first_clu}_{name}")),
                        name: name.clone(),
                        full_path: format!(r"{drive_id}\{name}"),
                        parent_path: format!(r"{drive_id}\"),
                        ext: ext.clone(),
                        category: if is_dir { "folders".to_string() } else { categorize_extension(&ext).to_string() },
                        size: stream_data_len,
                        is_dir,
                        created: None,
                        modified: None,
                        deleted_at: None,
                        source: RecoverySource::ExFatDeleted,
                        health: if phys_off.is_some() { HealthStatus::Good } else { HealthStatus::Partial },
                        health_pct: if phys_off.is_some() { 90 } else { 40 },
                        trim_status: "exfat_contiguous".to_string(),
                        resident: false,
                        mft_record: None,
                        data_runs: runs,
                        cluster_size: bps as u32,
                        source_drive: drive_id.to_string(),
                        physical_offset: phys_off,
                        vss_path: None,
                        real_source_path: None,
                        resident_bytes_b64: None,
                        compressed: false,
                        notes: format!("Deleted exFAT entry (cluster {first_clu})"),
                    });
                }
                i += sec_count + 1;
                continue;
            }
        }
        i += 1;
    }
    Ok((out, bytes_read))
}

// ======================= ext2 / ext3 / ext4 =======================

pub fn scan_ext_volume(
    vol: &mut RawVolume,
    drive_id: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<RecoveredItem>, u64), String> {
    let sb = vol.read_vec(1024, 1024)?;
    if sb.len() < 1024 || u16::from_le_bytes([sb[56], sb[57]]) != 0xEF53 {
        return Err("Not a valid ext2/3/4 superblock".to_string());
    }
    let inodes_count = u32::from_le_bytes(sb[0..4].try_into().unwrap_or([0; 4])) as u64;
    let log_block_size = u32::from_le_bytes(sb[24..28].try_into().unwrap_or([0; 4]));
    let inodes_per_group = u32::from_le_bytes(sb[40..44].try_into().unwrap_or([0; 4])) as u64;
    let inode_size = u16::from_le_bytes([sb[88], sb[89]]).max(128) as usize;
    let block_size = 1024u64 << log_block_size.min(6);
    if inodes_per_group == 0 {
        return Err("Invalid ext inodes_per_group".to_string());
    }
    // Block Group Descriptor table follows superblock (block 2 if block_size==1024 else block 1)
    let bgdt_off = if block_size == 1024 { 2048 } else { block_size };
    let bgd = vol.read_vec(bgdt_off, 64)?;
    let inode_table_block = u32::from_le_bytes(bgd[8..12].try_into().unwrap_or([0; 4])) as u64;
    if inode_table_block == 0 {
        return Err("Invalid ext inode table offset".to_string());
    }
    let scan_inodes = inodes_per_group.min(inodes_count).min(4096) as usize;
    let it_bytes = vol.read_vec(inode_table_block * block_size, scan_inodes * inode_size)?;
    let bytes_read = 1024 + 64 + it_bytes.len() as u64;
    let mut out = Vec::new();

    for idx in 0..scan_inodes {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let off = idx * inode_size;
        if off + 128 > it_bytes.len() {
            break;
        }
        let ino = &it_bytes[off..off + inode_size];
        let mode = u16::from_le_bytes([ino[0], ino[1]]);
        let size_lo = u32::from_le_bytes(ino[4..8].try_into().unwrap_or([0; 4])) as u64;
        let dtime = u32::from_le_bytes(ino[20..24].try_into().unwrap_or([0; 4])) as i64;
        let flags = u32::from_le_bytes(ino[32..36].try_into().unwrap_or([0; 4]));
        if dtime == 0 || size_lo == 0 || mode == 0 {
            continue;
        }
        let is_ext4_extents = (flags & 0x80000) != 0;
        let mut runs = Vec::new();
        if is_ext4_extents {
            // Extent header magic 0xF30A at inode i_block (offset 40)
            let eh_magic = u16::from_le_bytes([ino[40], ino[41]]);
            let eh_entries = u16::from_le_bytes([ino[42], ino[43]]) as usize;
            let eh_depth = u16::from_le_bytes([ino[46], ino[47]]);
            if eh_magic == 0xF30A && eh_depth == 0 {
                for e_idx in 0..eh_entries.min(4) {
                    let eo = 52 + e_idx * 12;
                    let len = u16::from_le_bytes([ino[eo + 4], ino[eo + 5]]) as u64;
                    let start_hi = u16::from_le_bytes([ino[eo + 6], ino[eo + 7]]) as u64;
                    let start_lo = u32::from_le_bytes(ino[eo + 8..eo + 12].try_into().unwrap_or([0; 4])) as u64;
                    let phys_block = (start_hi << 32) | start_lo;
                    if len > 0 && phys_block > 0 {
                        runs.push(DataRun { lcn: Some(phys_block as i64), length: len });
                    }
                }
            }
        } else {
            // Direct block pointers (12 x u32)
            for b_idx in 0..12 {
                let bo = 40 + b_idx * 4;
                let blk = u32::from_le_bytes(ino[bo..bo + 4].try_into().unwrap_or([0; 4])) as i64;
                if blk > 0 {
                    runs.push(DataRun { lcn: Some(blk), length: 1 });
                }
            }
        }
        if runs.is_empty() {
            continue;
        }
        let ino_num = idx + 1;
        let phys_off = runs.first().and_then(|r| r.lcn).map(|b| (b as u64) * block_size);
        out.push(RecoveredItem {
            id: make_item_id(RecoverySource::ExtDeleted, drive_id, &format!("ext_ino_{ino_num}")),
            name: format!("inode_{ino_num}.bin"),
            full_path: format!(r"{drive_id}\[ext_deleted]\inode_{ino_num}.bin"),
            parent_path: format!(r"{drive_id}\[ext_deleted]"),
            ext: "bin".to_string(),
            category: "other".to_string(),
            size: size_lo,
            is_dir: (mode & 0xF000) == 0x4000,
            created: None,
            modified: super::unix_to_iso(dtime),
            deleted_at: super::unix_to_iso(dtime),
            source: RecoverySource::ExtDeleted,
            health: HealthStatus::Good,
            health_pct: 84,
            trim_status: "ext_inode".to_string(),
            resident: false,
            mft_record: Some(ino_num as u64),
            data_runs: runs,
            cluster_size: block_size as u32,
            source_drive: drive_id.to_string(),
            physical_offset: phys_off,
            vss_path: None,
            real_source_path: None,
            resident_bytes_b64: None,
            compressed: false,
            notes: format!("Deleted ext2/3/4 inode #{ino_num}"),
        });
    }
    Ok((out, bytes_read))
}
