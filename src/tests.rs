#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    use crate::engine::carver::{carve_volume, CarveConfig};
    use crate::engine::fs_other::{detect_fs_type, scan_exfat_volume, scan_ext_volume, scan_fat_volume};
    use crate::engine::ntfs::{apply_usa_fixup, decode_data_runs, decompress_lznt1, scan_ntfs_volume};
    use crate::engine::preview::{generate_preview, read_item_bytes};
    use crate::engine::raw_io::{is_all_zero_fast, shannon_entropy, RawVolume};
    use crate::engine::recover::{is_same_drive_overwrite_risk, recover_items};
    use crate::engine::recycle_bin::parse_i_file;
    use crate::engine::signatures::full_extension_catalog;
    use crate::engine::{drive_info, HealthStatus, RecoverySource};
    use crate::storage::{map_win32_lang_id, normalize_language_code};
    use crate::updater::{is_newer_version, normalize_semver};

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("storm_recovery_unit_tests");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(name)
    }

    fn write_usa(rec: &mut [u8], sec_sz: usize, usn: u16) {
        let usa_off = 42usize;
        let sectors = rec.len() / sec_sz;
        rec[4..6].copy_from_slice(&(usa_off as u16).to_le_bytes());
        rec[6..8].copy_from_slice(&((sectors + 1) as u16).to_le_bytes());
        rec[usa_off..usa_off + 2].copy_from_slice(&usn.to_le_bytes());
        for i in 0..sectors {
            let end = (i + 1) * sec_sz;
            let orig = [rec[end - 2], rec[end - 1]];
            rec[usa_off + 2 + i * 2..usa_off + 4 + i * 2].copy_from_slice(&orig);
            rec[end - 2..end].copy_from_slice(&usn.to_le_bytes());
        }
    }

    fn make_file_name_attr(parent_id: u64, name: &str, real_size: u64) -> Vec<u8> {
        let name_u16: Vec<u16> = name.encode_utf16().collect();
        let val_len = 66 + name_u16.len() * 2;
        let padded = (val_len + 7) & !7;
        let mut attr = vec![0u8; 24 + padded];
        let alen = attr.len() as u32;
        attr[0..4].copy_from_slice(&0x30u32.to_le_bytes());
        attr[4..8].copy_from_slice(&alen.to_le_bytes());
        attr[8] = 0; // resident
        attr[16..20].copy_from_slice(&(val_len as u32).to_le_bytes());
        attr[20..22].copy_from_slice(&24u16.to_le_bytes());
        // $FILE_NAME value
        attr[24..32].copy_from_slice(&parent_id.to_le_bytes());
        attr[24 + 48..24 + 56].copy_from_slice(&real_size.to_le_bytes());
        attr[24 + 64] = name_u16.len() as u8;
        attr[24 + 65] = 3; // Win32 & DOS
        for (i, u) in name_u16.iter().enumerate() {
            let o = 24 + 66 + i * 2;
            attr[o..o + 2].copy_from_slice(&u.to_le_bytes());
        }
        attr
    }

    fn make_resident_data_attr(payload: &[u8]) -> Vec<u8> {
        let padded = (payload.len() + 7) & !7;
        let mut attr = vec![0u8; 24 + padded];
        let alen = attr.len() as u32;
        attr[0..4].copy_from_slice(&0x80u32.to_le_bytes());
        attr[4..8].copy_from_slice(&alen.to_le_bytes());
        attr[8] = 0; // resident
        attr[9] = 0; // unnamed
        attr[16..20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        attr[20..22].copy_from_slice(&24u16.to_le_bytes());
        attr[24..24 + payload.len()].copy_from_slice(payload);
        attr
    }

    fn make_non_resident_data_attr(lcn: u8, len_clu: u8, real_size: u64) -> Vec<u8> {
        let mut attr = vec![0u8; 72];
        attr[0..4].copy_from_slice(&0x80u32.to_le_bytes());
        attr[4..8].copy_from_slice(&72u32.to_le_bytes());
        attr[8] = 1; // non-resident
        attr[9] = 0; // unnamed
        attr[32..34].copy_from_slice(&64u16.to_le_bytes()); // runs offset
        attr[48..56].copy_from_slice(&real_size.to_le_bytes()); // real size
        // Run header: 1 byte len, 1 byte offset => 0x11
        attr[64] = 0x11;
        attr[65] = len_clu;
        attr[66] = lcn;
        attr[67] = 0x00;
        attr
    }

    fn make_mft_record(flags: u16, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut rec = vec![0u8; 1024];
        rec[0..4].copy_from_slice(b"FILE");
        rec[20..22].copy_from_slice(&56u16.to_le_bytes());
        rec[22..24].copy_from_slice(&flags.to_le_bytes());
        let mut off = 56usize;
        for a in attrs {
            rec[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        rec[off..off + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        write_usa(&mut rec, 512, 0x0007);
        rec
    }

    #[test]
    fn synthetic_ntfs_recovers_resident_intact_and_detects_trim_zeroed() {
        let cluster_sz = 4096usize;
        let total_clusters = 64usize;
        let mut img = vec![0u8; total_clusters * cluster_sz];

        // Boot sector: NTFS, 512 bps, 8 spc (4096 cluster), MFT at LCN 4, 1024-byte MFT records (-10)
        img[3..11].copy_from_slice(b"NTFS    ");
        img[11..13].copy_from_slice(&512u16.to_le_bytes());
        img[13] = 8;
        img[40..48].copy_from_slice(&((total_clusters * 8) as u64).to_le_bytes());
        img[48..56].copy_from_slice(&4u64.to_le_bytes());
        img[56..64].copy_from_slice(&4u64.to_le_bytes());
        img[64] = (-10i8) as u8;
        img[68] = (-12i8) as u8;

        // Place $Bitmap at LCN 20 (mark cluster 32 as allocated -> overwritten test)
        img[20 * cluster_sz + (32 / 8)] |= 1 << (32 % 8);
        // Place intact non-resident payload at LCN 30
        let intact_payload = b"STORM_RECOVERY_INTACT_NVME_CLUSTER_DATA_2026_OK!".repeat(120);
        img[30 * cluster_sz..30 * cluster_sz + intact_payload.len()].copy_from_slice(&intact_payload);
        // LCN 31 stays ALL ZERO -> simulates NVMe Samsung 990 PRO TRIM DZAT!
        // LCN 32 holds random/overwritten bytes while marked allocated in $Bitmap
        for b in &mut img[32 * cluster_sz..32 * cluster_sz + 1024] {
            *b = 0xAB;
        }

        let mft_off = 4 * cluster_sz;
        let write_rec = |buf: &mut [u8], idx: usize, rec: &[u8]| {
            let o = mft_off + idx * 1024;
            buf[o..o + 1024].copy_from_slice(rec);
        };

        // Record 0: $MFT covering 10 clusters starting at LCN 4 (40 records)
        write_rec(&mut img, 0, &make_mft_record(1, &[make_file_name_attr(5, "$MFT", 40960), make_non_resident_data_attr(4, 10, 40960)]));
        // Record 5: Root dir "."
        write_rec(&mut img, 5, &make_mft_record(3, &[make_file_name_attr(5, ".", 0)]));
        // Record 6: $Bitmap at LCN 20
        write_rec(&mut img, 6, &make_mft_record(1, &[make_file_name_attr(5, "$Bitmap", 4096), make_non_resident_data_attr(20, 1, 4096)]));
        // Record 18: Deleted folder "Projects" under root
        write_rec(&mut img, 18, &make_mft_record(2, &[make_file_name_attr(5, "Projects", 0)]));
        // Record 19: TRIM-IMMUNE deleted RESIDENT file inside "Projects"
        let res_data = b"Secret NVMe TRIM-immune resident note saved inside MFT!";
        write_rec(&mut img, 19, &make_mft_record(0, &[make_file_name_attr(18, "note.txt", res_data.len() as u64), make_resident_data_attr(res_data)]));
        // Record 20: Intact non-resident deleted file inside "Projects"
        write_rec(&mut img, 20, &make_mft_record(0, &[make_file_name_attr(18, "report.bin", intact_payload.len() as u64), make_non_resident_data_attr(30, 2, intact_payload.len() as u64)]));
        // Record 21: TRIM-ZEROED deleted file at LCN 31
        write_rec(&mut img, 21, &make_mft_record(0, &[make_file_name_attr(18, "trimmed.docx", 4096), make_non_resident_data_attr(31, 1, 4096)]));
        // Record 22: Overwritten deleted file at LCN 32 ($Bitmap bit set)
        write_rec(&mut img, 22, &make_mft_record(0, &[make_file_name_attr(18, "overwritten.bin", 1024), make_non_resident_data_attr(32, 1, 1024)]));
        // Make sure LCN 31 is truly zeroed (and note: LCN 30 holds intact_payload of 48*120 = 5760 bytes, which spills into LCN 31!)
        assert!(intact_payload.len() <= 2 * cluster_sz);
        // Put TRIM-zeroed file at LCN 40 (completely untouched!) instead of LCN 31
        write_rec(&mut img, 21, &make_mft_record(0, &[make_file_name_attr(18, "trimmed.docx", 4096), make_non_resident_data_attr(40, 1, 4096)]));

        let img_path = temp_file("synth_ntfs.img");
        std::fs::write(&img_path, &img).unwrap();

        let mut vol = RawVolume::open(&img_path.to_string_lossy(), true).unwrap();
        assert_eq!(detect_fs_type(&mut vol).as_deref(), Some("NTFS"));
        let cancel = AtomicBool::new(false);
        let report = scan_ntfs_volume(&mut vol, "C:", None, true, 1000, &cancel, |_, _, _| {}).unwrap();

        let note = report.items.iter().find(|i| i.name == "note.txt").expect("resident note.txt found");
        assert_eq!(note.source, RecoverySource::NtfsMftResident);
        assert_eq!(note.health, HealthStatus::Excellent);
        assert_eq!(note.health_pct, 100);
        assert!(note.full_path.contains(r"Projects\note.txt"));
        assert_eq!(read_item_bytes(note, &img_path.to_string_lossy(), true, 1024).unwrap(), res_data);

        let rep = report.items.iter().find(|i| i.name == "report.bin").expect("non-resident report.bin found");
        assert_eq!(rep.health, HealthStatus::Excellent);
        assert_eq!(read_item_bytes(rep, &img_path.to_string_lossy(), true, intact_payload.len()).unwrap(), intact_payload);

        let trimmed = report.items.iter().find(|i| i.name == "trimmed.docx").expect("trimmed.docx found");
        assert_eq!(trimmed.health, HealthStatus::TrimZeroed);
        assert_eq!(trimmed.health_pct, 0);
        assert_eq!(trimmed.trim_status, "trimmed_zeroed");

        let ov = report.items.iter().find(|i| i.name == "overwritten.bin").expect("overwritten.bin found");
        assert_eq!(ov.health, HealthStatus::Overwritten);

        // Verify live preview & batch folder recovery
        let pv = generate_preview(note, &img_path.to_string_lossy(), true);
        assert_eq!(pv.mode, "text");
        assert!(pv.text_content.unwrap().contains("TRIM-immune"));

        let out_dir = temp_file("ntfs_restored_out");
        let _ = std::fs::remove_dir_all(&out_dir);
        let res = recover_items(&[note.clone(), rep.clone()], &out_dir, &img_path.to_string_lossy(), true, true);
        assert_eq!(res.recovered_count, 2);
        assert_eq!(res.failed_count, 0);
        assert_eq!(std::fs::read(out_dir.join("Projects").join("note.txt")).unwrap(), res_data);
    }

    #[test]
    fn ntfs_data_runs_usa_and_lznt1() {
        let runs = decode_data_runs(&[0x11, 0x04, 0x10, 0x11, 0x02, 0x0A, 0x01, 0x03, 0x00]);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].lcn, Some(0x10));
        assert_eq!(runs[0].length, 4);
        assert_eq!(runs[1].lcn, Some(0x1A));
        assert_eq!(runs[2].lcn, None); // sparse

        let mut rec = vec![0x42u8; 1024];
        write_usa(&mut rec, 512, 0x1234);
        assert!(apply_usa_fixup(&mut rec, 512));
        assert_eq!(rec[510], 0x42);

        // Uncompressed LZNT1 block (chunk header bit 15 = 0)
        let mut raw_blk = vec![0u8; 2 + 5];
        raw_blk[0..2].copy_from_slice(&4u16.to_le_bytes()); // len-1 = 4 => 5 bytes
        raw_blk[2..7].copy_from_slice(b"HELLO");
        assert_eq!(decompress_lznt1(&raw_blk, 5), b"HELLO");
    }

    #[test]
    fn recycle_bin_i_file_v1_and_v2() {
        let path_str = r"C:\Users\Storm\Desktop\Important.pdf";
        let utf16: Vec<u8> = path_str.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()).collect();
        let mut v2 = Vec::new();
        v2.extend_from_slice(&2u64.to_le_bytes());
        v2.extend_from_slice(&12345u64.to_le_bytes());
        v2.extend_from_slice(&133_500_000_000_000_000u64.to_le_bytes());
        v2.extend_from_slice(&((utf16.len() / 2) as u32).to_le_bytes());
        v2.extend_from_slice(&utf16);
        let parsed = parse_i_file(&v2).expect("v2 header");
        assert_eq!(parsed.version, 2);
        assert_eq!(parsed.original_size, 12345);
        assert_eq!(parsed.original_path, path_str);

        let mut v1 = Vec::new();
        v1.extend_from_slice(&1u64.to_le_bytes());
        v1.extend_from_slice(&999u64.to_le_bytes());
        v1.extend_from_slice(&133_500_000_000_000_000u64.to_le_bytes());
        v1.extend_from_slice(&utf16);
        let p1 = parse_i_file(&v1).expect("v1 header");
        assert_eq!(p1.version, 1);
        assert_eq!(p1.original_path, path_str);
    }

    #[test]
    fn carver_finds_png_pdf_zip_sqlite_and_skips_trim_zeros() {
        assert!(full_extension_catalog().len() >= 200, "Must expose 200+ extensions");

        let mut disk = vec![0u8; 65536];
        // PNG at offset 4096
        let mut png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(b"\x00\x00\x00\x0DIHDRfakeihdrdata");
        png.extend_from_slice(&[0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]);
        disk[4096..4096 + png.len()].copy_from_slice(&png);

        // PDF at offset 12288
        let pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n";
        disk[12288..12288 + pdf.len()].copy_from_slice(pdf);

        // DOCX (ZIP with word/) at offset 20480
        let mut docx = vec![0x50, 0x4B, 0x03, 0x04];
        docx.extend_from_slice(b"____word/document.xml____");
        docx.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
        docx.extend_from_slice(&[0u8; 18]);
        disk[20480..20480 + docx.len()].copy_from_slice(&docx);

        // SQLite 3 DB at offset 28672 (page size 4096, 2 pages = 8192 bytes)
        let mut sq = vec![0u8; 64];
        sq[0..16].copy_from_slice(b"SQLite format 3\x00");
        sq[16..18].copy_from_slice(&4096u16.to_be_bytes());
        sq[28..32].copy_from_slice(&2u32.to_be_bytes());
        disk[28672..28672 + sq.len()].copy_from_slice(&sq);

        let img_path = temp_file("carve_test.raw");
        std::fs::write(&img_path, &disk).unwrap();
        let mut vol = RawVolume::open(&img_path.to_string_lossy(), true).unwrap();

        let cfg = CarveConfig {
            drive_id: "IMG:".to_string(),
            max_bytes: disk.len() as u64,
            fast_skip_trim_zeros: true,
            cluster_size: 4096,
            bitmap: None,
            enabled_extensions: None,
            custom_signatures: Vec::new(),
            max_results: 50,
            worker_threads: 2,
        };
        let rep = carve_volume(&mut vol, &cfg, &AtomicBool::new(false), |_, _, _, _| {});
        assert!(rep.zero_blocks_skipped >= 10, "Should fast-skip zero 4KB blocks");
        let exts: Vec<&str> = rep.items.iter().map(|i| i.ext.as_str()).collect();
        assert!(exts.contains(&"png"), "missing png in {exts:?}");
        assert!(exts.contains(&"pdf"), "missing pdf in {exts:?}");
        assert!(exts.contains(&"docx"), "missing docx in {exts:?}");
        assert!(exts.contains(&"sqlite"), "missing sqlite in {exts:?}");

        let png_item = rep.items.iter().find(|i| i.ext == "png").unwrap();
        assert_eq!(png_item.size, png.len() as u64);
        assert_eq!(read_item_bytes(png_item, &img_path.to_string_lossy(), true, 1024).unwrap(), png);
    }

    #[test]
    fn fat32_exfat_ext4_synthetic_detection() {
        // Minimal FAT32 with one deleted entry "TEST.TXT"
        let mut fat = vec![0u8; 65536];
        fat[11..13].copy_from_slice(&512u16.to_le_bytes());
        fat[13] = 1; // 1 spc
        fat[14..16].copy_from_slice(&32u16.to_le_bytes()); // reserved
        fat[16] = 2; // fats
        fat[36..40].copy_from_slice(&8u32.to_le_bytes()); // fat sz32
        fat[44..48].copy_from_slice(&2u32.to_le_bytes()); // root clu
        fat[82..90].copy_from_slice(b"FAT32   ");
        let data_off = (32 + 16) * 512;
        fat[data_off] = 0xE5;
        fat[data_off + 1..data_off + 8].copy_from_slice(b"EST    ");
        fat[data_off + 8..data_off + 11].copy_from_slice(b"TXT");
        fat[data_off + 26..data_off + 28].copy_from_slice(&3u16.to_le_bytes());
        fat[data_off + 28..data_off + 32].copy_from_slice(&12u32.to_le_bytes());
        fat[data_off + 512..data_off + 524].copy_from_slice(b"FAT32_HELLO!");

        let fat_path = temp_file("synth_fat32.img");
        std::fs::write(&fat_path, &fat).unwrap();
        let mut fvol = RawVolume::open(&fat_path.to_string_lossy(), true).unwrap();
        assert_eq!(detect_fs_type(&mut fvol).as_deref(), Some("FAT32"));
        let (f_items, _) = scan_fat_volume(&mut fvol, "E:", &AtomicBool::new(false)).unwrap();
        assert_eq!(f_items.len(), 1);
        assert_eq!(f_items[0].ext, "txt");

        // Minimal exFAT with deleted file "photo.jpg"
        let mut ex = vec![0u8; 65536];
        ex[3..11].copy_from_slice(b"EXFAT   ");
        ex[88..92].copy_from_slice(&32u32.to_le_bytes()); // heap offset in sectors
        ex[96..100].copy_from_slice(&2u32.to_le_bytes()); // root cluster 2
        ex[108] = 9; // 512 bps
        ex[109] = 0; // 1 spc
        let ro = 32 * 512;
        ex[ro] = 0x05; ex[ro + 1] = 2; // deleted file + 2 secondary
        ex[ro + 32] = 0x40; ex[ro + 32 + 20..ro + 32 + 24].copy_from_slice(&3u32.to_le_bytes());
        ex[ro + 32 + 24..ro + 32 + 32].copy_from_slice(&50u64.to_le_bytes());
        ex[ro + 64] = 0x41;
        for (i, u) in "photo.jpg".encode_utf16().enumerate() {
            ex[ro + 66 + i * 2..ro + 68 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        let ex_path = temp_file("synth_exfat.img");
        std::fs::write(&ex_path, &ex).unwrap();
        let mut evol = RawVolume::open(&ex_path.to_string_lossy(), true).unwrap();
        assert_eq!(detect_fs_type(&mut evol).as_deref(), Some("exFAT"));
        let (e_items, _) = scan_exfat_volume(&mut evol, "G:", &AtomicBool::new(false)).unwrap();
        assert_eq!(e_items.len(), 1);
        assert_eq!(e_items[0].name, "photo.jpg");

        // Minimal ext4 superblock + deleted inode
        let mut ext = vec![0u8; 65536];
        ext[1024..1028].copy_from_slice(&16u32.to_le_bytes()); // inodes_count
        ext[1024 + 40..1024 + 44].copy_from_slice(&16u32.to_le_bytes()); // inodes_per_group
        ext[1024 + 56..1024 + 58].copy_from_slice(&0xEF53u16.to_le_bytes());
        ext[1024 + 88..1024 + 90].copy_from_slice(&256u16.to_le_bytes()); // inode_size
        ext[1024 + 96..1024 + 100].copy_from_slice(&0x0040u32.to_le_bytes()); // extent feature
        // BGD at offset 2048 -> inode table at block 5
        ext[2048 + 8..2048 + 12].copy_from_slice(&5u32.to_le_bytes());
        let ino = 5 * 1024;
        ext[ino..ino + 2].copy_from_slice(&0x81A4u16.to_le_bytes()); // regular file
        ext[ino + 4..ino + 8].copy_from_slice(&200u32.to_le_bytes()); // size
        ext[ino + 20..ino + 24].copy_from_slice(&1700000000u32.to_le_bytes()); // dtime
        ext[ino + 32..ino + 36].copy_from_slice(&0x80000u32.to_le_bytes()); // extents flag
        ext[ino + 40..ino + 42].copy_from_slice(&0xF30Au16.to_le_bytes()); // extent magic
        ext[ino + 42..ino + 44].copy_from_slice(&1u16.to_le_bytes()); // 1 entry
        ext[ino + 52 + 4..ino + 52 + 6].copy_from_slice(&1u16.to_le_bytes()); // len 1
        ext[ino + 52 + 8..ino + 52 + 12].copy_from_slice(&10u32.to_le_bytes()); // phys block 10
        let ext_path = temp_file("synth_ext4.img");
        std::fs::write(&ext_path, &ext).unwrap();
        let mut xvol = RawVolume::open(&ext_path.to_string_lossy(), true).unwrap();
        assert_eq!(detect_fs_type(&mut xvol).as_deref(), Some("ext4"));
        let (x_items, _) = scan_ext_volume(&mut xvol, "Z:", &AtomicBool::new(false)).unwrap();
        assert_eq!(x_items.len(), 1);
    }

    #[test]
    fn storm_standards_language_semver_and_live_c_drive() {
        assert_eq!(normalize_language_code(""), "auto");
        assert_eq!(normalize_language_code("ru"), "ru");
        assert_eq!(map_win32_lang_id(0x0419), "ru");
        assert_eq!(map_win32_lang_id(0x0407), "de");
        assert_eq!(map_win32_lang_id(0x0401), "ar");
        assert_eq!(map_win32_lang_id(0x0409), "en");

        assert_eq!(normalize_semver("v1.0.0"), Some((1, 0, 0)));
        assert_eq!(normalize_semver("1.0.0"), Some((1, 0, 0)));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("v1.0.0", "1.0.0"));
        assert!(is_newer_version("1.0.1", "1.0.0"));
        assert!(is_same_drive_overwrite_risk("C:", r"C:\Restored"));
        assert!(!is_same_drive_overwrite_risk("C:", r"F:\Restored"));

        assert!(is_all_zero_fast(&[0u8; 4096]));
        assert!(!is_all_zero_fast(&[0, 0, 0, 1]));
        assert!(shannon_entropy(&[0u8; 256]) < 0.01);

        // Live non-destructive Windows hardware probe on C:
        let drives = drive_info::enumerate_drives();
        let c_drv = drives.iter().find(|d| d.id == "C:").expect("System C: drive detected");
        assert_eq!(c_drv.file_system, "NTFS");
        assert!(c_drv.total_bytes > 100 * 1024 * 1024 * 1024);
        assert_eq!(c_drv.disable_delete_notify, Some(0));
    }
}
