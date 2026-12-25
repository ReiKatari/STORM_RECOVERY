use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

use super::raw_io::{is_all_zero_fast, shannon_entropy, zero_sector_pct, RawVolume};
use super::{HexLine, PreviewData, RecoveredItem, RecoverySource};

fn detect_magic_label(bytes: &[u8]) -> &'static str {
    if bytes.is_empty() {
        return "Empty";
    }
    if is_all_zero_fast(&bytes[..bytes.len().min(4096)]) {
        return "ALL-ZERO (NVMe TRIM DZAT)";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) { return "JPEG Image (FF D8 FF)"; }
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return "PNG Image (89 50 4E 47)"; }
    if bytes.starts_with(b"GIF8") { return "GIF Animation"; }
    if bytes.starts_with(b"BM") { return "Windows BMP Bitmap"; }
    if bytes.starts_with(b"RIFF") && bytes.len() >= 12 {
        return match &bytes[8..12] {
            b"WEBP" => "WebP Image (RIFF)",
            b"WAVE" => "WAV Audio (RIFF)",
            b"AVI " => "AVI Video (RIFF)",
            _ => "RIFF Container",
        };
    }
    if bytes.starts_with(b"%PDF-") { return "PDF Document"; }
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) { return "ZIP / Office OOXML / EPUB"; }
    if bytes.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) { return "7-Zip Archive"; }
    if bytes.starts_with(b"Rar!") { return "RAR Archive"; }
    if bytes.starts_with(b"SQLite format 3") { return "SQLite 3 Database"; }
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) { return "OLE2 Compound Document"; }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" { return "ISO BMFF (MP4/MOV/M4A/HEIC)"; }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) { return "Matroska / WebM Video"; }
    if bytes.starts_with(b"fLaC") { return "FLAC Lossless Audio"; }
    if bytes.starts_with(b"ID3") { return "MP3 Audio (ID3v2)"; }
    if bytes.starts_with(b"MZ") { return "Windows PE Executable / DLL"; }
    if bytes.starts_with(&[0x7F, 0x45, 0x4C, 0x46]) { return "ELF Binary"; }
    if bytes.starts_with(b"wOF2") { return "WOFF2 Font"; }
    if bytes.starts_with(b"{\\rtf") { return "RTF Document"; }
    if bytes.iter().take(256).all(|&b| b == 9 || b == 10 || b == 13 || (32..=126).contains(&b) || b >= 0xC0) {
        return "Plain Text / Source Code";
    }
    "Binary Data"
}

fn build_hex_lines(bytes: &[u8]) -> Vec<HexLine> {
    let mut lines = Vec::new();
    let max_bytes = bytes.len().min(2048);
    for (row_idx, chunk) in bytes[..max_bytes].chunks(16).enumerate() {
        let off = format!("{:08X}", row_idx * 16);
        let hex = chunk
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let ascii: String = chunk
            .iter()
            .map(|&b| if (32..=126).contains(&b) { b as char } else { '.' })
            .collect();
        let is_zero = chunk.iter().all(|&b| b == 0);
        lines.push(HexLine { offset: off, hex, ascii, is_zero });
    }
    lines
}

fn decode_text_preview(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let slice = &bytes[..bytes.len().min(32768)];
    if slice.starts_with(&[0xFF, 0xFE]) && slice.len() >= 4 {
        let u16s: Vec<u16> = slice[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Some(String::from_utf16_lossy(&u16s));
    }
    if let Ok(s) = std::str::from_utf8(slice) {
        let printable = s.chars().filter(|c| !c.is_control() || matches!(*c, '\n' | '\r' | '\t')).count();
        if s.is_empty() || (printable as f32 / s.chars().count() as f32) > 0.85 {
            return Some(s.to_string());
        }
    }
    None
}

/// Reads preview bytes directly from resident MFT, Recycle Bin, VSS, Shield, Artifact, or Raw Volume.
pub fn read_item_bytes(
    item: &RecoveredItem,
    raw_volume_path: &str,
    is_image_file: bool,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(ref b64) = item.resident_bytes_b64 {
        let data = B64.decode(b64).map_err(|e| format!("Base64 decode failed: {e}"))?;
        let take = data.len().min(max_bytes);
        return Ok(data[..take].to_vec());
    }
    if let Some(ref real_path) = item.real_source_path {
        use std::io::Read;
        let mut f = std::fs::File::open(real_path)
            .map_err(|e| format!("Cannot open source payload '{real_path}': {e}"))?;
        let mut buf = vec![0u8; (item.size as usize).min(max_bytes).max(1)];
        let n = f.read(&mut buf).map_err(|e| format!("Read failed: {e}"))?;
        buf.truncate(n);
        return Ok(buf);
    }
    if let Some(ref vss_path) = item.vss_path {
        use std::io::Read;
        let mut f = std::fs::File::open(vss_path)
            .map_err(|e| format!("Cannot open VSS snapshot file: {e}"))?;
        let mut buf = vec![0u8; (item.size as usize).min(max_bytes).max(1)];
        let n = f.read(&mut buf).map_err(|e| format!("Read failed: {e}"))?;
        buf.truncate(n);
        return Ok(buf);
    }

    let mut vol = RawVolume::open(raw_volume_path, is_image_file)?;
    if !item.data_runs.is_empty() {
        return super::ntfs::read_ntfs_item_bytes(&mut vol, item, Some(max_bytes));
    }
    if let Some(off) = item.physical_offset {
        let want = (item.size as usize).min(max_bytes);
        return vol.read_vec(off, want);
    }
    Err(match item.source {
        RecoverySource::NtfsI30Slack | RecoverySource::NtfsUsnJournal | RecoverySource::RefsJournal => {
            "Metadata-only record (filename preserved after MFT slot reuse; try Deep Signature Carving).".to_string()
        }
        _ => "No readable payload location stored for this entry.".to_string(),
    })
}

pub fn generate_preview(
    item: &RecoveredItem,
    raw_volume_path: &str,
    is_image_file: bool,
) -> PreviewData {
    let max_preview = if item.category == "images" { 4 * 1024 * 1024 } else { 64 * 1024 };
    match read_item_bytes(item, raw_volume_path, is_image_file, max_preview) {
        Ok(bytes) => {
            let entropy = shannon_entropy(&bytes[..bytes.len().min(8192)]);
            let zero_pct = zero_sector_pct(&bytes[..bytes.len().min(8192)]);
            let magic_label = detect_magic_label(&bytes).to_string();
            let hex_lines = build_hex_lines(&bytes);

            let image_data_uri = if item.category == "images" && zero_pct < 99.0 && !bytes.is_empty() {
                let mime = match item.ext.as_str() {
                    "jpg" | "jpeg" => Some("image/jpeg"),
                    "png" => Some("image/png"),
                    "gif" => Some("image/gif"),
                    "bmp" => Some("image/bmp"),
                    "webp" => Some("image/webp"),
                    "ico" => Some("image/x-icon"),
                    "svg" => Some("image/svg+xml"),
                    _ => None,
                };
                mime.map(|m| format!("data:{m};base64,{}", B64.encode(&bytes)))
            } else {
                None
            };

            let text_content = if image_data_uri.is_none() && zero_pct < 99.0 {
                decode_text_preview(&bytes)
            } else {
                None
            };

            let mode = if image_data_uri.is_some() {
                "image"
            } else if text_content.is_some() {
                "text"
            } else {
                "hex"
            }
            .to_string();

            PreviewData {
                id: item.id.clone(),
                name: item.name.clone(),
                mode,
                image_data_uri,
                text_content,
                hex_lines,
                entropy,
                zero_pct,
                magic_label,
                error: None,
            }
        }
        Err(err) => PreviewData {
            id: item.id.clone(),
            name: item.name.clone(),
            mode: "none".to_string(),
            image_data_uri: None,
            text_content: None,
            hex_lines: Vec::new(),
            entropy: 0.0,
            zero_pct: 100.0,
            magic_label: "Unavailable".to_string(),
            error: Some(err),
        },
    }
}
