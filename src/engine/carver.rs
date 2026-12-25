use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use aho_corasick::AhoCorasick;

use super::raw_io::{is_all_zero_fast, shannon_entropy, RawVolume};
use super::signatures::{compile_custom_signature, builtin_carve_signatures};
use super::{
    categorize_extension, make_item_id, CustomSignature, HealthStatus, RecoveredItem,
    RecoverySource,
};

pub struct CarveConfig {
    pub drive_id: String,
    pub max_bytes: u64,
    pub fast_skip_trim_zeros: bool,
    pub cluster_size: u32,
    pub bitmap: Option<Vec<u8>>,
    pub enabled_extensions: Option<HashSet<String>>,
    pub custom_signatures: Vec<CustomSignature>,
    pub max_results: usize,
    pub worker_threads: usize,
}

pub struct CarveReport {
    pub items: Vec<RecoveredItem>,
    pub bytes_scanned: u64,
    pub zero_blocks_skipped: u64,
}

struct ActiveSig {
    ext: String,
    category: String,
    description: String,
    header: Vec<u8>,
    offset: usize,
    footer: Option<Vec<u8>>,
    max_size: u64,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Inspects ZIP local/central headers to classify DOCX/XLSX/PPTX/EPUB/ODT/APK/JAR accurately.
fn refine_zip_subtype(data: &[u8]) -> (&'static str, &'static str) {
    let head_len = data.len().min(4096);
    let head = &data[..head_len];
    if find_subslice(head, b"word/").is_some() {
        return ("docx", "documents");
    }
    if find_subslice(head, b"xl/").is_some() {
        return ("xlsx", "documents");
    }
    if find_subslice(head, b"ppt/").is_some() {
        return ("pptx", "documents");
    }
    if find_subslice(head, b"application/epub+zip").is_some() {
        return ("epub", "documents");
    }
    if find_subslice(head, b"opendocument.text").is_some() {
        return ("odt", "documents");
    }
    if find_subslice(head, b"opendocument.spreadsheet").is_some() {
        return ("ods", "documents");
    }
    if find_subslice(head, b"opendocument.presentation").is_some() {
        return ("odp", "documents");
    }
    if find_subslice(head, b"AndroidManifest.xml").is_some() {
        return ("apk", "archives");
    }
    if find_subslice(head, b"META-INF/").is_some() {
        return ("jar", "archives");
    }
    ("zip", "archives")
}

/// Refines RIFF container subtype (WAV vs AVI vs WebP) and returns exact file size.
fn parse_riff_size_and_type(data: &[u8]) -> Option<(u64, &'static str, &'static str)> {
    if data.len() < 12 || &data[0..4] != b"RIFF" {
        return None;
    }
    let body_sz = u32::from_le_bytes(data[4..8].try_into().ok()?) as u64;
    let total = body_sz.checked_add(8)?;
    if total < 20 || total > 512 * 1024 * 1024 {
        return None;
    }
    let (ext, cat) = match &data[8..12] {
        b"WAVE" => ("wav", "audio"),
        b"AVI " => ("avi", "video"),
        b"WEBP" => ("webp", "images"),
        _ => ("riff", "other"),
    };
    Some((total, ext, cat))
}

/// Refines ISO BMFF (`ftyp` at offset 4) subtype (MP4, MOV, M4A, HEIC, AVIF, CR3) and walks atoms.
fn parse_bmff_size_and_type(data: &[u8]) -> Option<(u64, &'static str, &'static str)> {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return None;
    }
    let brand = &data[8..12];
    let (ext, cat) = match brand {
        b"heic" | b"heix" | b"hevc" => ("heic", "images"),
        b"mif1" | b"msf1" => ("heif", "images"),
        b"avif" => ("avif", "images"),
        b"crx " => ("cr3", "images"),
        b"M4A " | b"M4B " => ("m4a", "audio"),
        b"M4V " => ("m4v", "video"),
        b"qt  " => ("mov", "video"),
        b"3gp4" | b"3gp5" | b"3gp6" => ("3gp", "video"),
        _ => ("mp4", "video"),
    };
    // Walk top-level MP4 boxes within our available buffer to compute structural length
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let sz = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as u64;
        if sz == 0 {
            break;
        }
        let btype = &data[pos + 4..pos + 8];
        if !btype.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            break;
        }
        let real_sz = if sz == 1 && pos + 16 <= data.len() {
            u64::from_be_bytes(data[pos + 8..pos + 16].try_into().ok()?)
        } else {
            sz
        };
        if real_sz < 8 {
            break;
        }
        pos = pos.saturating_add(real_sz as usize);
        if pos > 512 * 1024 * 1024 {
            break;
        }
    }
    if pos < 16 {
        return None;
    }
    Some((pos as u64, ext, cat))
}

/// Computes exact structural file length where header/footer parsers allow exact sizing.
fn compute_structural_size(sig: &ActiveSig, slice: &[u8]) -> Option<(u64, String, String)> {
    match sig.ext.as_str() {
        "png" => {
            if let Some(pos) = find_subslice(slice, &[0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]) {
                return Some(((pos + 8) as u64, "png".to_string(), "images".to_string()));
            }
            None
        }
        "bmp" => {
            if slice.len() >= 14 && slice[6..10] == [0, 0, 0, 0] {
                let sz = u32::from_le_bytes(slice[2..6].try_into().ok()?) as u64;
                let data_off = u32::from_le_bytes(slice[10..14].try_into().ok()?) as u64;
                if sz >= 54 && sz <= sig.max_size && data_off >= 54 && data_off < sz {
                    return Some((sz, "bmp".to_string(), "images".to_string()));
                }
            }
            None
        }
        "sqlite" => {
            if slice.len() >= 32 {
                let page_sz = u16::from_be_bytes([slice[16], slice[17]]) as u64;
                let page_cnt = u32::from_be_bytes(slice[28..32].try_into().ok()?) as u64;
                let real_ps = if page_sz == 1 { 65536 } else { page_sz };
                if real_ps >= 512 && real_ps.is_power_of_two() && page_cnt > 0 {
                    let tot = real_ps.saturating_mul(page_cnt);
                    if tot <= sig.max_size {
                        return Some((tot, "sqlite".to_string(), "databases".to_string()));
                    }
                }
            }
            None
        }
        "7z" => {
            if slice.len() >= 32 {
                let next_off = u64::from_le_bytes(slice[12..20].try_into().ok()?);
                let next_sz = u64::from_le_bytes(slice[20..28].try_into().ok()?);
                let tot = 32u64.saturating_add(next_off).saturating_add(next_sz);
                if next_sz > 0 && tot <= sig.max_size {
                    return Some((tot, "7z".to_string(), "archives".to_string()));
                }
            }
            None
        }
        "zip" => {
            if let Some(pos) = find_subslice(slice, &[0x50, 0x4B, 0x05, 0x06]) {
                if pos + 22 <= slice.len() {
                    let comment_len = u16::from_le_bytes([slice[pos + 20], slice[pos + 21]]) as usize;
                    let tot = (pos + 22 + comment_len) as u64;
                    let (ext, cat) = refine_zip_subtype(&slice[..slice.len().min(tot as usize)]);
                    return Some((tot, ext.to_string(), cat.to_string()));
                }
            }
            None
        }
        "pdf" => {
            if let Some(pos) = find_subslice(slice, b"%%EOF") {
                let mut end = pos + 5;
                if end < slice.len() && slice[end] == b'\r' { end += 1; }
                if end < slice.len() && slice[end] == b'\n' { end += 1; }
                return Some((end as u64, "pdf".to_string(), "documents".to_string()));
            }
            None
        }
        "jpg" => {
            // Require valid JFIF/Exif/Adobe/SOF marker byte at offset 3 to avoid false positives
            if slice.len() < 16 || !matches!(slice[3], 0xE0..=0xEF | 0xDB | 0xC0 | 0xC4 | 0xFE) {
                return None;
            }
            // Walk JPEG segments to find genuine EOI FFD9
            let mut pos = 2usize;
            while pos + 4 <= slice.len() {
                if slice[pos] != 0xFF {
                    // Inside entropy-coded scan data after SOS (0xFFDA)
                    if let Some(eoi_rel) = find_subslice(&slice[pos..], &[0xFF, 0xD9]) {
                        return Some(((pos + eoi_rel + 2) as u64, "jpg".to_string(), "images".to_string()));
                    }
                    break;
                }
                let marker = slice[pos + 1];
                if marker == 0xD9 {
                    return Some(((pos + 2) as u64, "jpg".to_string(), "images".to_string()));
                }
                if marker == 0xDA {
                    if let Some(eoi_rel) = find_subslice(&slice[pos + 2..], &[0xFF, 0xD9]) {
                        return Some(((pos + 2 + eoi_rel + 2) as u64, "jpg".to_string(), "images".to_string()));
                    }
                    break;
                }
                if marker == 0x00 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
                    pos += 2;
                    continue;
                }
                let seg_len = u16::from_be_bytes([slice[pos + 2], slice[pos + 3]]) as usize;
                if seg_len < 2 {
                    break;
                }
                pos += 2 + seg_len;
            }
            None
        }
        "wav" => parse_riff_size_and_type(slice).map(|(sz, e, c)| (sz, e.to_string(), c.to_string())),
        "mp4" => parse_bmff_size_and_type(slice).map(|(sz, e, c)| (sz, e.to_string(), c.to_string())),
        _ => {
            if let Some(ref ftr) = sig.footer {
                if let Some(pos) = find_subslice(&slice[sig.header.len().min(slice.len())..], ftr) {
                    let tot = (sig.header.len() + pos + ftr.len()) as u64;
                    return Some((tot, sig.ext.clone(), sig.category.clone()));
                }
            }
            // Fallback bounded conservative size for header-only signatures
            let default_sz = (slice.len() as u64).min(sig.max_size).min(4 * 1024 * 1024);
            if default_sz >= sig.header.len() as u64 + 16 {
                Some((default_sz, sig.ext.clone(), sig.category.clone()))
            } else {
                None
            }
        }
    }
}

fn is_cluster_allocated(bitmap: &[u8], byte_off: u64, cluster_size: u32) -> bool {
    let lcn = byte_off / (cluster_size.max(512) as u64);
    let idx = (lcn / 8) as usize;
    let bit = (lcn % 8) as u8;
    if idx >= bitmap.len() {
        return false;
    }
    (bitmap[idx] & (1 << bit)) != 0
}

/// High-speed Aho-Corasick multi-signature carver with NVMe TRIM zero-page fast-skip.
pub fn carve_volume<F>(
    vol: &mut RawVolume,
    cfg: &CarveConfig,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> CarveReport
where
    F: FnMut(u8, u64, u64, usize),
{
    let mut active: Vec<ActiveSig> = Vec::new();
    for s in builtin_carve_signatures() {
        // Skip ultra-short 2-byte false-positive-prone signatures unless explicitly requested
        if s.header.len() < 3 && s.ext != "bm" && s.ext != "bmp" {
            continue;
        }
        if let Some(ref flt) = cfg.enabled_extensions {
            if !flt.contains(&s.ext.to_ascii_lowercase()) {
                continue;
            }
        }
        active.push(ActiveSig {
            ext: s.ext.to_string(),
            category: s.category.to_string(),
            description: s.description.to_string(),
            header: s.header.to_vec(),
            offset: s.offset,
            footer: s.footer.map(|f| f.to_vec()),
            max_size: s.max_size,
        });
    }
    for cs in &cfg.custom_signatures {
        if !cs.enabled {
            continue;
        }
        if let Some((hdr, ftr)) = compile_custom_signature(cs) {
            let ext = cs.ext.trim_start_matches('.').to_ascii_lowercase();
            let cat = if cs.category.is_empty() { categorize_extension(&ext).to_string() } else { cs.category.clone() };
            active.push(ActiveSig {
                ext,
                category: cat,
                description: cs.description.clone(),
                header: hdr,
                offset: cs.header_offset,
                footer: ftr,
                max_size: cs.max_size_bytes.max(1024),
            });
        }
    }

    if active.is_empty() {
        return CarveReport { items: Vec::new(), bytes_scanned: 0, zero_blocks_skipped: 0 };
    }

    let patterns: Vec<&[u8]> = active.iter().map(|s| s.header.as_slice()).collect();
    let Ok(ac) = AhoCorasick::new(patterns) else {
        return CarveReport { items: Vec::new(), bytes_scanned: 0, zero_blocks_skipped: 0 };
    };

    let chunk_size = 4 * 1024 * 1024usize;
    let total = cfg.max_bytes.min(vol.size());
    let mut off = 0u64;
    let mut bytes_scanned = 0u64;
    let mut zero_blocks_skipped = 0u64;
    let mut items = Vec::new();
    let mut seen_offsets = HashSet::new();
    let sector_align = if vol.is_image { 1usize } else { 512usize };

    while off < total && items.len() < cfg.max_results && !cancel.load(Ordering::Relaxed) {
        let want = (total - off).min(chunk_size as u64) as usize;
        let Ok(buf) = vol.read_vec(off, want) else {
            break;
        };
        if buf.is_empty() {
            break;
        }
        bytes_scanned += buf.len() as u64;

        // Fast 4 KB block zero-skip (huge speedup on Samsung 990 PRO NVMe TRIMmed regions)
        let block_sz = 4096usize;
        let mut bpos = 0usize;
        while bpos < buf.len() && items.len() < cfg.max_results && !cancel.load(Ordering::Relaxed) {
            let bend = (bpos + block_sz).min(buf.len());
            let block = &buf[bpos..bend];
            if cfg.fast_skip_trim_zeros && is_all_zero_fast(block) {
                zero_blocks_skipped += 1;
                bpos = bend;
                continue;
            }
            if let Some(ref bm) = cfg.bitmap {
                if is_cluster_allocated(bm, off + bpos as u64, cfg.cluster_size) {
                    bpos = bend;
                    continue;
                }
            }

            // Scan matches inside non-zero unallocated block
            for mat in ac.find_iter(block) {
                if items.len() >= cfg.max_results {
                    break;
                }
                let sig = &active[mat.pattern().as_usize()];
                if mat.start() < sig.offset {
                    continue;
                }
                let local_start = bpos + mat.start() - sig.offset;
                if sector_align > 1 && ((off + local_start as u64) % sector_align as u64) != 0 {
                    continue;
                }
                let abs_off = off + local_start as u64;
                if !seen_offsets.insert(abs_off) {
                    continue;
                }

                // Grab lookahead window (from current chunk, or read fresh up to 16 MB for footer parsing)
                let avail_in_buf = &buf[local_start..];
                let sized = if avail_in_buf.len() >= 1024 * 1024 || vol.size() <= off + buf.len() as u64 {
                    compute_structural_size(sig, avail_in_buf)
                } else {
                    let probe = vol.read_vec(abs_off, 2 * 1024 * 1024).unwrap_or_else(|_| avail_in_buf.to_vec());
                    compute_structural_size(sig, &probe)
                };

                let Some((real_size, final_ext, final_cat)) = sized else {
                    continue;
                };
                if real_size < 32 {
                    continue;
                }

                let ent_sample = &buf[local_start..(local_start + 512).min(buf.len())];
                let ent = shannon_entropy(ent_sample);
                let health_pct = if ent > 0.5 { 92 } else { 65 };
                let idx_num = items.len() + 1;
                let name = format!("carved_{idx_num:05}_{abs_off:08X}.{final_ext}");

                items.push(RecoveredItem {
                    id: make_item_id(RecoverySource::DeepCarved, &cfg.drive_id, &format!("carve_{abs_off}_{final_ext}")),
                    name: name.clone(),
                    full_path: format!(r"{}\[Carved_{}]\{name}", cfg.drive_id, final_cat.to_ascii_uppercase()),
                    parent_path: format!(r"{}\[Carved_{}]", cfg.drive_id, final_cat.to_ascii_uppercase()),
                    ext: final_ext,
                    category: final_cat,
                    size: real_size,
                    is_dir: false,
                    created: None,
                    modified: None,
                    deleted_at: None,
                    source: RecoverySource::DeepCarved,
                    health: if health_pct >= 85 { HealthStatus::Good } else { HealthStatus::Partial },
                    health_pct,
                    trim_status: "carved_untrimmed".to_string(),
                    resident: false,
                    mft_record: None,
                    data_runs: Vec::new(),
                    cluster_size: cfg.cluster_size,
                    source_drive: cfg.drive_id.clone(),
                    physical_offset: Some(abs_off),
                    vss_path: None,
                    real_source_path: None,
                    resident_bytes_b64: None,
                    compressed: false,
                    notes: format!("Signature carved ({}, offset 0x{abs_off:X}, entropy {ent:.2})", sig.description),
                });
            }
            bpos = bend;
        }

        off += buf.len() as u64;
        let pct = if total > 0 { ((off * 100) / total).min(100) as u8 } else { 100 };
        on_progress(pct, bytes_scanned, zero_blocks_skipped, items.len());
    }

    CarveReport {
        items,
        bytes_scanned,
        zero_blocks_skipped,
    }
}
