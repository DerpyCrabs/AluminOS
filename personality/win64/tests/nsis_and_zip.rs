use aluminos_win64::nsis::{
    ExecutableKind, NsisError, classify_executable, crc32, decompress_lzma1_raw, extract_nsis,
    extract_zip, inflate_raw, parse_steam_manifest,
};

fn build_minimal_pe(machine: u16, opt_magic: u16) -> Vec<u8> {
    let mut pe = vec![0u8; 0x100];
    pe[0..2].copy_from_slice(b"MZ");
    let lfanew: u32 = 0x80;
    pe[0x3c..0x40].copy_from_slice(&lfanew.to_le_bytes());
    let off = lfanew as usize;
    pe[off..off + 4].copy_from_slice(b"PE\0\0");
    pe[off + 4..off + 6].copy_from_slice(&machine.to_le_bytes());
    let opt_size: u16 = if opt_magic == 0x20b { 0xF0 } else { 0xE0 };
    pe[off + 20..off + 22].copy_from_slice(&opt_size.to_le_bytes());
    pe[off + 24..off + 26].copy_from_slice(&opt_magic.to_le_bytes());
    pe
}

fn append_nsis_first_header(buf: &mut Vec<u8>, flags: u32, hdr_len: u32, payload: &[u8]) -> usize {
    let header_offset = buf.len();
    let arc_len = (28 + payload.len()) as u32;
    buf.extend_from_slice(&flags.to_le_bytes());
    buf.extend_from_slice(b"\xef\xbe\xad\xdeNullsoftInst");
    buf.extend_from_slice(&hdr_len.to_le_bytes());
    buf.extend_from_slice(&arc_len.to_le_bytes());
    buf.extend_from_slice(payload);
    header_offset
}

struct ZipSpec<'a> {
    name: &'a str,
    method: u16,
    comp_data: &'a [u8],
    uncomp_size: u32,
    crc32: u32,
}

fn build_zip(entries: &[ZipSpec<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for e in entries {
        let local_offset = out.len() as u32;
        let name_bytes = e.name.as_bytes();
        let name_len = name_bytes.len() as u16;
        let comp_size = e.comp_data.len() as u32;

        // Local File Header (30 bytes + name)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&e.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&e.crc32.to_le_bytes());
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&e.uncomp_size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(e.comp_data);

        // Central Directory Header (46 bytes + name)
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0u16.to_le_bytes()); // flags
        cd.extend_from_slice(&e.method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&e.crc32.to_le_bytes());
        cd.extend_from_slice(&comp_size.to_le_bytes());
        cd.extend_from_slice(&e.uncomp_size.to_le_bytes());
        cd.extend_from_slice(&name_len.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&cd);

    // End of Central Directory (22 bytes)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk num
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    out
}

#[test]
fn classify_pe64_pe32_nsis_and_invalid() {
    let pe64 = build_minimal_pe(0x8664, 0x020b);
    assert_eq!(classify_executable(&pe64), ExecutableKind::Pe64);

    let pe32 = build_minimal_pe(0x014c, 0x010b);
    assert_eq!(classify_executable(&pe32), ExecutableKind::Pe32Other);

    let mut pe32_nsis = build_minimal_pe(0x014c, 0x010b);
    pe32_nsis.resize(0x200, 0);
    let expected_off = append_nsis_first_header(&mut pe32_nsis, 0, 68, &[0u8; 72]);
    assert_eq!(expected_off, 0x200);
    assert_eq!(
        classify_executable(&pe32_nsis),
        ExecutableKind::Pe32Nsis {
            header_offset: 0x200
        }
    );

    assert_eq!(classify_executable(&[]), ExecutableKind::Unknown);
    assert_eq!(classify_executable(b"ELF\x7fnotape"), ExecutableKind::Unknown);

    // Mismatched machine/magic is Unknown.
    let bad_combo = build_minimal_pe(0x8664, 0x010b);
    assert_eq!(classify_executable(&bad_combo), ExecutableKind::Unknown);
}

#[test]
fn lzma1_raw_decodes_python_steam_props_and_enforces_limits() {
    let mut expected = Vec::new();
    expected.extend_from_slice(b"AluminOS pure-Rust LZMA1 verification payload! ");
    expected.extend(0u8..=255u8);
    for _ in 0..12 {
        expected.extend_from_slice(b"SteamBootstrapper_English ");
    }
    for _ in 0..30 {
        expected.extend_from_slice(b"ABCD");
    }
    for _ in 0..16 {
        expected.extend_from_slice(b"0123456789abcdef");
    }
    expected.extend_from_slice(b"AluminOS pure-Rust LZMA1 verification payload! ");
    expected.extend((0u8..=255u8).rev());
    assert_eq!(expected.len(), 1294);

    // lc=3, lp=0, pb=2 (0x5d), dict_size=8 MiB (0x0080_0000 LE) — exact SteamSetup.exe props.
    let props = [0x5d, 0x00, 0x00, 0x80, 0x00];
    let lzma_comp: &[u8] = &[
        0x00, 0x20, 0x9b, 0x0a, 0xa6, 0xef, 0x2c, 0x79, 0x4d, 0x11, 0xc0, 0x70, 0xcb, 0x69, 0xf4,
        0x45, 0xb6, 0xe3, 0xaf, 0x95, 0x71, 0x75, 0x22, 0x67, 0xba, 0x78, 0x55, 0x34, 0x10, 0x49,
        0x03, 0x4f, 0xe2, 0xe3, 0xbe, 0x62, 0xf0, 0xd9, 0x89, 0x0d, 0xf8, 0x77, 0xda, 0xcc, 0xd9,
        0xa8, 0x85, 0x67, 0x67, 0x11, 0xdc, 0xea, 0xfa, 0x92, 0x6f, 0xaa, 0x54, 0x53, 0xe4, 0x65,
        0x02, 0xa2, 0xed, 0x49, 0xdc, 0x6f, 0xee, 0xfb, 0x1b, 0x81, 0x8c, 0x0e, 0x14, 0x90, 0xf9,
        0x6b, 0x0e, 0x43, 0x4b, 0x44, 0xef, 0x23, 0x33, 0x75, 0xae, 0xb3, 0x91, 0x75, 0x9f, 0x13,
        0x21, 0x6b, 0x6b, 0x21, 0xcb, 0xa1, 0x6d, 0x0b, 0x1f, 0x53, 0x84, 0x69, 0x14, 0x04, 0xf0,
        0xb8, 0xc1, 0x5e, 0x7a, 0xcd, 0x64, 0xdd, 0x70, 0x56, 0xf1, 0x82, 0x5d, 0x4e, 0xfa, 0xba,
        0x6a, 0xa3, 0x02, 0x0c, 0x36, 0x89, 0x73, 0x84, 0xe5, 0xc0, 0x28, 0x46, 0x42, 0xf5, 0xe5,
        0x23, 0x84, 0xfe, 0xcc, 0x73, 0x27, 0x44, 0x88, 0x2f, 0xa3, 0xe4, 0x86, 0xb4, 0x4c, 0xd4,
        0x30, 0x85, 0x9a, 0x14, 0x1d, 0xfb, 0x73, 0x79, 0xed, 0x0b, 0x51, 0xab, 0x1f, 0x81, 0x03,
        0x3a, 0xd7, 0x4e, 0xdf, 0xe3, 0x22, 0x90, 0x1c, 0xd0, 0xc4, 0xd7, 0xd3, 0xf4, 0xf7, 0x52,
        0x49, 0xb3, 0xbf, 0xe1, 0x29, 0x8a, 0x48, 0xe6, 0x53, 0x94, 0xda, 0x56, 0xb4, 0x5f, 0xca,
        0xf2, 0x08, 0xbc, 0xcf, 0x07, 0x08, 0x11, 0x75, 0x45, 0x5d, 0x4f, 0x89, 0x31, 0xbf, 0x64,
        0x67, 0xd1, 0xbf, 0x10, 0xe9, 0x26, 0xcc, 0x95, 0x61, 0xbc, 0xd5, 0xe3, 0xf5, 0xba, 0xaf,
        0xd6, 0x36, 0xf2, 0x37, 0x0c, 0x8a, 0x2f, 0x66, 0xb1, 0x43, 0x69, 0x26, 0x95, 0xed, 0x41,
        0x74, 0x8e, 0xa2, 0xf9, 0xa6, 0xdc, 0x04, 0xd3, 0xf3, 0x8d, 0x89, 0x09, 0x04, 0x59, 0xac,
        0x97, 0x17, 0x28, 0x16, 0x5c, 0x4a, 0xc5, 0xa7, 0x87, 0xc1, 0xc1, 0xfe, 0x33, 0xdc, 0x18,
        0xcd, 0x10, 0xa6, 0x16, 0x34, 0x8a, 0x70, 0x62, 0x58, 0xac, 0x23, 0x14, 0xa5, 0x2e, 0xe3,
        0xb1, 0x05, 0xc1, 0x32, 0x0a, 0xb5, 0x5e, 0x95, 0xe3, 0x2c, 0xa9, 0x51, 0xa3, 0x51, 0x4d,
        0xc7, 0x43, 0x1e, 0x5f, 0xe4, 0x10, 0x64, 0xf8, 0xa3, 0x4f, 0x9f, 0xf5, 0xc5, 0x77, 0x40,
        0x57, 0xe5, 0xa5, 0xdb, 0x47, 0x3d, 0x4c, 0xb2, 0x26, 0xa0, 0xcd, 0x31, 0x03, 0x50, 0xae,
        0x31, 0xd4, 0x6a, 0x24, 0xa6, 0x6d, 0x0e, 0x62, 0xbf, 0x8b, 0x27, 0xae, 0xed, 0xc0, 0x52,
        0xca, 0xbe, 0xbe, 0x52, 0xb1, 0x77, 0xb3, 0x8c, 0x72, 0x7e, 0x1e, 0x0d, 0xd8, 0x5b, 0xb1,
        0xe3, 0xd2, 0xe7, 0x4a, 0x8d, 0x24, 0x69, 0x3e, 0x7c, 0xc0, 0xb6, 0x00, 0xed, 0x29, 0xe3,
        0x21, 0xb4, 0x74, 0x8a, 0x53, 0x49, 0x18, 0x88, 0xa2, 0xea, 0x4e, 0x63, 0x8f, 0x57, 0x6f,
        0x8f, 0xb4, 0xa8, 0xb1, 0x64, 0xa1, 0x66, 0x19, 0x4c, 0xcb, 0x81, 0xc4, 0xe9, 0xf6, 0x69,
        0xfc, 0x02, 0xb7, 0x41, 0xfb, 0x27, 0x54, 0x81, 0x6f, 0x48, 0xa6, 0xb1, 0xb8, 0x42, 0x22,
        0xba, 0x48, 0x2d, 0xcb, 0xf3, 0x1f, 0x02, 0x3a, 0x77, 0xe2, 0xc6, 0xa0, 0x09, 0xa2, 0x7e,
        0xfc, 0x43, 0x3a, 0x8a, 0x81, 0xdd, 0x63, 0x34, 0xa1, 0x62, 0x13, 0xbb, 0x69, 0xa2, 0x9a,
        0xc5, 0x33, 0xbb, 0xf7, 0x68, 0x10, 0x41, 0xd2, 0xd2, 0x78, 0xe7, 0x59, 0x87, 0xb8, 0xe3,
        0xc4, 0xab, 0xdc, 0xae, 0xca, 0x1f, 0x45, 0x90, 0x89, 0x28, 0x31, 0x48, 0xd8, 0xbc, 0x94,
        0x80, 0xd3, 0x4f, 0x4a, 0x5e, 0xcc, 0x03, 0x82, 0xa6, 0x4e, 0x7c, 0x4f, 0x70, 0x31, 0x50,
        0x67, 0xfc, 0xc3, 0xa6, 0xff, 0xfe, 0xf8, 0xa7, 0xf0,
    ];

    let decoded = decompress_lzma1_raw(props, lzma_comp, 64 * 1024).expect("lzma1 decode");
    assert_eq!(decoded, expected);

    // Trailing bytes after EOS marker must be ignored cleanly.
    let mut with_trailer = lzma_comp.to_vec();
    with_trailer.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    let decoded_trailer =
        decompress_lzma1_raw(props, &with_trailer, 64 * 1024).expect("lzma1 decode with trailer");
    assert_eq!(decoded_trailer, expected);

    // Non-zero lp=1, pb=1 stream (lc=2, lp=1, pb=1 => 0x38, dict=64 KiB).
    let mut expected2 = Vec::new();
    for _ in 0..20 {
        expected2.extend_from_slice(b"lp1_pb1_test_");
    }
    for _ in 0..15 {
        expected2.extend_from_slice(b"XYZ12345");
    }
    expected2.extend_from_slice(b"lp1_pb1_test_");
    let lzma_comp2: &[u8] = &[
        0x00, 0x36, 0x1c, 0x02, 0x57, 0x54, 0x95, 0x99, 0x6c, 0x21, 0xdc, 0x6f, 0x8f, 0x58, 0xfb,
        0xc6, 0x4c, 0xd7, 0x80, 0xe6, 0x70, 0xab, 0x2b, 0xf9, 0x8b, 0x08, 0x98, 0x2a, 0xec, 0xa7,
        0x6e, 0x52, 0x0d, 0xeb, 0xff, 0xff, 0x3b, 0x13, 0x00, 0x00,
    ];
    let decoded2 =
        decompress_lzma1_raw([0x38, 0x00, 0x00, 0x01, 0x00], lzma_comp2, 8192).expect("lp1 decode");
    assert_eq!(decoded2, expected2);

    // Limit enforcement & invalid headers.
    assert_eq!(
        decompress_lzma1_raw(props, lzma_comp, 128),
        Err(NsisError::OutputLimitExceeded)
    );
    assert_eq!(
        decompress_lzma1_raw([225, 0, 0, 1, 0], lzma_comp, 1024),
        Err(NsisError::InvalidLzmaProperties)
    );
    assert_eq!(
        decompress_lzma1_raw(props, &[1, 2, 3, 4, 5, 6], 1024),
        Err(NsisError::LzmaCorrupt)
    );
    assert_eq!(
        decompress_lzma1_raw(props, &[0, 1, 2], 1024),
        Err(NsisError::Truncated)
    );
}

#[test]
fn extract_nsis_solid_lzma1_steam_bootstrapper_layout() {
    // Solid LZMA1 stream generated by Python with exact SteamSetup.exe props (lc=3, lp=0, pb=2, 8 MiB)
    // containing UTF-16LE strings + EW_EXTRACTFILE entries for Steam.exe, steambootstrapper_english.txt,
    // prefixed steambootstrapper_french.txt, temporary plugin DLLs, duplicate entry, and traversal entry.
    let solid_lzma: &[u8] = &[
        0x00, 0x16, 0x00, 0x7c, 0x1c, 0x55, 0xe1, 0x39, 0x43, 0x28, 0x73, 0xca, 0xc8, 0xe0, 0xb0,
        0x62, 0xb9, 0x9e, 0x3b, 0xf3, 0xbf, 0x13, 0xb0, 0x06, 0x76, 0xce, 0x6f, 0xf9, 0x70, 0x3f,
        0x78, 0x9f, 0xdd, 0x4f, 0x5a, 0x0f, 0xce, 0x2d, 0x2c, 0xc5, 0xfd, 0x2f, 0x30, 0x3e, 0x83,
        0x19, 0xe0, 0x98, 0x17, 0x85, 0x64, 0xa2, 0x38, 0xb0, 0x63, 0xde, 0xe0, 0xe9, 0x2d, 0x83,
        0x30, 0x72, 0xff, 0xe1, 0x30, 0x44, 0x14, 0x82, 0x33, 0x34, 0xfe, 0x37, 0x7f, 0x78, 0x8d,
        0x87, 0xe5, 0x3e, 0x8c, 0x36, 0xef, 0x2a, 0xe5, 0x84, 0x82, 0x8b, 0xb1, 0xba, 0x68, 0xa9,
        0xe9, 0x5f, 0x36, 0xbc, 0x6a, 0x86, 0xfd, 0xe9, 0xa3, 0xfb, 0xc9, 0xc1, 0x06, 0xe2, 0x22,
        0xe5, 0x67, 0x65, 0x7e, 0xf5, 0x62, 0x66, 0xd1, 0x87, 0x18, 0xed, 0x87, 0xab, 0xf1, 0xe0,
        0x80, 0x4d, 0x18, 0x18, 0xe7, 0x07, 0x71, 0x39, 0xe5, 0x2e, 0x05, 0x42, 0x21, 0xaa, 0x59,
        0xe4, 0xbd, 0x70, 0x19, 0x33, 0x31, 0x83, 0x8c, 0x39, 0xe8, 0xa2, 0xa6, 0x2f, 0xe0, 0xab,
        0xc3, 0x71, 0xc7, 0xb1, 0x87, 0x00, 0x40, 0xc9, 0xd1, 0xa3, 0x7d, 0xd6, 0x2f, 0xfc, 0x90,
        0x7f, 0x23, 0xc7, 0x14, 0xc2, 0x43, 0x18, 0xd0, 0x60, 0xa0, 0xc5, 0x12, 0x22, 0x78, 0xdf,
        0x09, 0x6e, 0xb1, 0x13, 0x8d, 0xd7, 0x98, 0x68, 0x19, 0x98, 0x98, 0xd2, 0xc0, 0x03, 0x48,
        0xbe, 0xe8, 0xb3, 0x8f, 0xd5, 0x79, 0x23, 0x17, 0x6f, 0x6b, 0x17, 0xf5, 0xbe, 0xd1, 0x34,
        0xbb, 0x9a, 0xb6, 0x60, 0x63, 0xe6, 0xb2, 0xa0, 0x8b, 0x3c, 0x4a, 0x9b, 0x1d, 0x42, 0x5d,
        0xed, 0x77, 0x2e, 0xec, 0xee, 0x04, 0x57, 0x85, 0xb3, 0x01, 0x2b, 0x41, 0x79, 0xdb, 0xeb,
        0x6c, 0xf2, 0x6d, 0xfb, 0x52, 0x82, 0xac, 0x73, 0x6c, 0x9e, 0xe1, 0xb3, 0xd9, 0xfb, 0xac,
        0xce, 0xfb, 0xc2, 0xe0, 0x80, 0xc4, 0x38, 0xdd, 0xdf, 0xa7, 0xd7, 0x43, 0x6e, 0x49, 0xd2,
        0xd3, 0x30, 0xe0, 0xe7, 0xcf, 0x6f, 0xd3, 0x56, 0x8a, 0xf1, 0xba, 0xc0, 0x1c, 0xec, 0x4d,
        0xb6, 0x95, 0xbf, 0x8a, 0x00, 0x4f, 0xb3, 0x7f, 0xfd, 0x4c, 0x03, 0x7a,
    ];

    let mut payload = Vec::new();
    payload.extend_from_slice(&[0x5d, 0x00, 0x00, 0x80, 0x00]); // LZMA1 props
    payload.extend_from_slice(solid_lzma);
    payload.extend_from_slice(&0x1234_5678u32.to_le_bytes()); // simulated NSIS trailing CRC

    let mut pe = build_minimal_pe(0x014c, 0x010b);
    pe.resize(0x200, 0);
    let hdr_off = append_nsis_first_header(&mut pe, 0, 556, &payload);
    assert_eq!(
        classify_executable(&pe),
        ExecutableKind::Pe32Nsis {
            header_offset: hdr_off
        }
    );

    let archive = extract_nsis(&pe, 1024 * 1024).expect("extract solid LZMA1 NSIS");
    assert!(archive.is_steam_bootstrapper);

    let names: Vec<&str> = archive.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Steam.exe",
            "steambootstrapper_english.txt",
            "steambootstrapper_french.txt",
        ]
    );

    let mut expected_steam = b"MZ".to_vec();
    expected_steam.extend(std::iter::repeat_n(0x90u8, 62));
    expected_steam.extend_from_slice(b"STEAM_EXE_PAYLOAD_v1");
    assert_eq!(archive.files[0].data, expected_steam);
    assert_eq!(
        archive.files[1].data,
        b"\"Language\" \"English\"\n\"SteamBootstrapper_Updating\" \"Updating Steam...\"\n"
    );
    assert_eq!(archive.files[2].data, b"\"Language\" \"French\"\n");

    // Enforcing max_total_bytes rejects too-small caps cleanly.
    assert_eq!(extract_nsis(&pe, 128), Err(NsisError::OutputLimitExceeded));
}

#[test]
fn extract_nsis_uncompressed_ansi_and_nonsolid_zlib() {
    // 1. Uncompressed solid NSIS with ANSI strings (non-Steam).
    let mut strings = vec![0u8]; // string 0 = ""
    let idx_readme = strings.len() as u32;
    strings.extend_from_slice(b"docs\\readme.txt\0");

    let blob = b"Uncompressed ANSI NSIS content!";
    let mut datablocks = Vec::new();
    datablocks.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    datablocks.extend_from_slice(blob);

    let mut entries = Vec::new();
    for v in [20u32, 0, idx_readme, 0, 0, 0, 0] {
        entries.extend_from_slice(&v.to_le_bytes());
    }

    let entries_off = 68u32;
    let strings_off = entries_off + entries.len() as u32;
    let mut hdr = Vec::new();
    hdr.extend_from_slice(&0u32.to_le_bytes());
    for i in 0..8 {
        if i == 2 {
            hdr.extend_from_slice(&entries_off.to_le_bytes());
            hdr.extend_from_slice(&1u32.to_le_bytes());
        } else if i == 3 {
            hdr.extend_from_slice(&strings_off.to_le_bytes());
            hdr.extend_from_slice(&0u32.to_le_bytes());
        } else {
            hdr.extend_from_slice(&0u32.to_le_bytes());
            hdr.extend_from_slice(&0u32.to_le_bytes());
        }
    }
    hdr.extend_from_slice(&entries);
    hdr.extend_from_slice(&strings);

    let mut payload = Vec::new();
    payload.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
    payload.extend_from_slice(&hdr);
    payload.extend_from_slice(&datablocks);

    let mut pe = build_minimal_pe(0x014c, 0x010b);
    append_nsis_first_header(&mut pe, 4, hdr.len() as u32, &payload);

    let arc = extract_nsis(&pe, 64 * 1024).expect("uncompressed ANSI NSIS");
    assert!(!arc.is_steam_bootstrapper);
    assert_eq!(arc.files.len(), 1);
    assert_eq!(arc.files[0].name, "docs/readme.txt");
    assert_eq!(arc.files[0].data, blob);

    // 2. Non-solid per-block raw DEFLATE header + mixed compressed/uncompressed datablocks.
    let defl_hdr: &[u8] = &[
        0x8d, 0x8f, 0x49, 0x0a, 0xc2, 0x50, 0x10, 0x44, 0x4b, 0xdd, 0x08, 0x6e, 0x3d, 0x42, 0x36,
        0x6e, 0x5c, 0x7b, 0x80, 0x80, 0x08, 0xa2, 0xa2, 0x88, 0x2e, 0x02, 0x12, 0x67, 0x21, 0x0e,
        0xe8, 0x47, 0xe2, 0x4e, 0xaf, 0xe2, 0x1d, 0x3c, 0x86, 0x77, 0xf2, 0x25, 0xc4, 0x89, 0x0c,
        0xe4, 0x37, 0xf5, 0x3b, 0x54, 0x55, 0xd7, 0xef, 0x48, 0xf1, 0x63, 0x83, 0x32, 0xb0, 0x0a,
        0x09, 0x62, 0xc2, 0x29, 0x66, 0x68, 0xd5, 0xa8, 0xd7, 0xc0, 0x3d, 0x45, 0x6b, 0x64, 0x68,
        0x49, 0x2b, 0xe4, 0xd1, 0x2a, 0x60, 0x9c, 0xa2, 0x8d, 0xc0, 0x23, 0x45, 0xf3, 0xc1, 0x33,
        0x96, 0x3a, 0x90, 0xd1, 0x42, 0xae, 0xb6, 0xaa, 0xd3, 0x7d, 0x20, 0x9d, 0x3e, 0xdc, 0x54,
        0x7b, 0xca, 0x84, 0xcc, 0x11, 0xe6, 0x40, 0x2d, 0xf8, 0x9a, 0x70, 0xef, 0xb4, 0x92, 0xa7,
        0x0d, 0xda, 0x9a, 0x59, 0xc3, 0xac, 0x61, 0xb6, 0xa4, 0xab, 0x6e, 0x72, 0xc8, 0xbd, 0x44,
        0x39, 0x41, 0xf2, 0x1c, 0xa7, 0x87, 0x6a, 0xa9, 0xa7, 0xb6, 0x86, 0x6a, 0xaa, 0xa5, 0x0e,
        0x1e, 0x9b, 0xde, 0xc7, 0xdd, 0x22, 0x2d, 0x70, 0xbb, 0xa1, 0xaf, 0xcb, 0x2b, 0x86, 0xe4,
        0x7d, 0xc8, 0x7e, 0xa7, 0xdf, 0xd9, 0x79, 0xf6, 0x5b, 0x72, 0x07, 0x3b, 0xce, 0xfe, 0xb6,
        0xab, 0x53, 0x0e, 0xfc, 0x99, 0x74, 0xef, 0xe7, 0x8f, 0x5f,
    ];
    let defl_steam: &[u8] = &[
        0xf3, 0x8d, 0x9a, 0x40, 0x11, 0x08, 0x0e, 0x71, 0x75, 0xf4, 0x8d, 0x77, 0x8d, 0x70, 0x8d,
        0x0f, 0x70, 0x8c, 0xf4, 0xf1, 0x77, 0x74, 0x89, 0x2f, 0x33, 0x04, 0x00,
    ];

    // Build non-solid datablocks matching the offsets baked into `defl_hdr`:
    // pos_steam = 0 (4+84=88), pos_en = 88 (4+70=74 -> 162), pos_plugin = 162 (4+15=19 -> 181), pos_fr = 181
    let mut ns_db = Vec::new();
    // Slot 0: compressed Steam.exe blob (padded to offset 88 so subsequent offsets stay identical).
    ns_db.extend_from_slice(&((defl_steam.len() as u32) | 0x8000_0000).to_le_bytes());
    ns_db.extend_from_slice(defl_steam);
    ns_db.resize(88, 0);
    let blob_en = b"\"Language\" \"English\"\n\"SteamBootstrapper_Updating\" \"Updating Steam...\"\n";
    ns_db.extend_from_slice(&(blob_en.len() as u32).to_le_bytes());
    ns_db.extend_from_slice(blob_en);
    ns_db.resize(181, 0);
    let blob_fr = b"\"Language\" \"French\"\n";
    ns_db.extend_from_slice(&(blob_fr.len() as u32).to_le_bytes());
    ns_db.extend_from_slice(blob_fr);

    let mut ns_payload = Vec::new();
    ns_payload.extend_from_slice(&((defl_hdr.len() as u32) | 0x8000_0000).to_le_bytes());
    ns_payload.extend_from_slice(defl_hdr);
    ns_payload.extend_from_slice(&ns_db);

    let mut ns_pe = build_minimal_pe(0x014c, 0x010b);
    append_nsis_first_header(&mut ns_pe, 4, 556, &ns_payload);

    let ns_arc = extract_nsis(&ns_pe, 64 * 1024).expect("non-solid zlib NSIS");
    assert!(ns_arc.is_steam_bootstrapper);
    assert_eq!(ns_arc.files.len(), 3);
    assert_eq!(ns_arc.files[0].name, "Steam.exe");
    assert_eq!(ns_arc.files[0].data.len(), 84);
    assert!(ns_arc.files[0].data.ends_with(b"STEAM_EXE_PAYLOAD_v1"));
    assert_eq!(ns_arc.files[1].name, "steambootstrapper_english.txt");
    assert_eq!(ns_arc.files[2].name, "steambootstrapper_french.txt");
}

#[test]
fn parse_valve_vdf_steam_client_win64_manifest() {
    let vdf = r#"
// Valve Steam client manifest (excerpt)
"win64"
{
	"version"		"1733265492"
	"bins_win64"
	{
		"file"		"bins_win64.zip.vz.a1b2c3d4e5f6"
		"size"		"14829104"
		"sha2"		"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
		"IsBootstrapperPackage"		"0"
	}
	"steam_win64"
	{
		"file"		"steam_win64.zip.vz.998877665544"
		"size"		"4194304"
		"sha2"		"fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"
	}
	"steam_win64_steamchina"
	{
		"file"		"steam_win64_steamchina.zip.vz.11223344"
		"size"		"4194300"
		"sha2"		"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
	}
	"public_all"
	{
		"file"		"public_all.zip.vz.55667788"
		"size"		"983040"
		"sha2"		"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
	}
	"overrides"
	{
		"steamchina"
		{
			"file"		"nested_override.zip"
			"size"		"123"
			"sha2"		"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
		}
	}
}
"kvsign2"
{
	"win64"		"deadbeef"
}
"kvsignatures"
{
	"win64"		"cafebabe"
}
"#;

    let manifest = parse_steam_manifest(vdf).expect("parse steam_client_win64");
    assert_eq!(manifest.version, "1733265492");
    assert_eq!(manifest.packages.len(), 3);

    assert_eq!(manifest.packages[0].key, "bins_win64");
    assert_eq!(manifest.packages[0].file, "bins_win64.zip.vz.a1b2c3d4e5f6");
    assert_eq!(manifest.packages[0].size, 14_829_104);
    assert_eq!(
        manifest.packages[0].sha256_hex,
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    );

    assert_eq!(manifest.packages[1].key, "steam_win64");
    assert_eq!(manifest.packages[1].size, 4_194_304);

    assert_eq!(manifest.packages[2].key, "public_all");
    assert_eq!(manifest.packages[2].size, 983_040);

    // Malformed manifests are rejected.
    assert_eq!(parse_steam_manifest(""), Err(NsisError::InvalidManifest));
    assert_eq!(
        parse_steam_manifest("\"win64\" { \"version\" \"1\""),
        Err(NsisError::InvalidManifest)
    );
    assert_eq!(
        parse_steam_manifest("\"win64\" { \"pkg\" { \"file\" \"a\" \"size\" \"notanumber\" \"sha2\" \"ab\" } }"),
        Err(NsisError::InvalidManifest)
    );
}

#[test]
fn extract_zip_store_deflate_fixed_dynamic_and_security_checks() {
    let store_plain = b"Plain STORED entry inside ZIP archive!";
    let fixed_plain = b"hello fixed huffman zip entry! hello fixed huffman!";
    let fixed_defl: &[u8] = &[
        0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0x48, 0xcb, 0xac, 0x48, 0x4d, 0x51, 0xc8, 0x28, 0x4d,
        0x4b, 0xcb, 0x4d, 0xcc, 0x53, 0xa8, 0xca, 0x2c, 0x50, 0x48, 0xcd, 0x2b, 0x29, 0xaa, 0x54,
        0x54, 0xc8, 0xc0, 0x94, 0x56, 0x04, 0x00,
    ];

    let mut dyn_plain = Vec::new();
    for _ in 0..6 {
        dyn_plain.extend_from_slice(
            b"The quick brown fox jumps over the lazy dog 0123456789. \
              AluminOS Win64 Steam bootstrapper dynamic Huffman verification! \
              ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz !@#$%^&*()_+ ",
        );
    }
    let dyn_defl: &[u8] = &[
        0xed, 0xce, 0xcb, 0x52, 0xc2, 0x30, 0x00, 0x85, 0xe1, 0x57, 0x39, 0x8c, 0xe0, 0x08, 0xcc,
        0x30, 0x88, 0x80, 0xb0, 0xa3, 0x88, 0xca, 0x55, 0x94, 0x96, 0xeb, 0x02, 0x27, 0xbd, 0x84,
        0xa6, 0x34, 0x49, 0x69, 0x13, 0x68, 0x79, 0x7a, 0xfb, 0x18, 0x2e, 0xba, 0x3e, 0xf3, 0x9f,
        0xf9, 0x2c, 0xdf, 0xc3, 0x45, 0x33, 0xe7, 0x0c, 0x3b, 0x96, 0x37, 0x01, 0x2a, 0x53, 0x04,
        0x9a, 0x47, 0x09, 0xe4, 0xd5, 0x8b, 0xa1, 0xf2, 0x39, 0x24, 0xf7, 0x0c, 0xae, 0x3c, 0xa1,
        0xf9, 0xdc, 0x7a, 0x69, 0x77, 0xba, 0xaf, 0xbd, 0x7e, 0x03, 0x46, 0xa8, 0x39, 0x13, 0x4b,
        0x13, 0x5b, 0x26, 0xba, 0x6d, 0x98, 0xca, 0x23, 0x1c, 0xb6, 0x94, 0x2a, 0x51, 0x31, 0x89,
        0xa2, 0x3c, 0x75, 0x33, 0x41, 0x38, 0x73, 0x30, 0xd6, 0x94, 0x72, 0x22, 0x90, 0xdf, 0x31,
        0xca, 0x1c, 0xa2, 0x98, 0x14, 0x25, 0x18, 0xc3, 0xb7, 0xd1, 0xfb, 0xc7, 0xe7, 0x78, 0x32,
        0x9d, 0xcd, 0x17, 0x5f, 0xcb, 0xef, 0x9f, 0x95, 0x69, 0xad, 0x37, 0xdb, 0xdd, 0xfe, 0x00,
        0x62, 0x3b, 0xae, 0x47, 0x4f, 0x3e, 0x0b, 0xce, 0x21, 0x17, 0x32, 0xba, 0xc4, 0x89, 0xd2,
        0xd7, 0x5b, 0x9a, 0xdd, 0x51, 0x1a, 0x3c, 0x94, 0x2b, 0xc7, 0xc7, 0xda, 0x53, 0xf5, 0xb7,
        0x0e, 0xab, 0xa0, 0x17, 0xf4, 0x82, 0xfe, 0xdf, 0xe9, 0x7f,
    ];

    // Also craft a raw DEFLATE stored block (BFINAL=1, BTYPE=00 => 0x01, len=4, nlen=!4, "TEST").
    let stored_defl_plain = b"TEST";
    let stored_defl: &[u8] = &[0x01, 0x04, 0x00, 0xfb, 0xff, b'T', b'E', b'S', b'T'];
    assert_eq!(inflate_raw(stored_defl, 64).unwrap(), stored_defl_plain);

    // Standard CRC-32 check vector: CRC-32("123456789") == 0xCBF43926.
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);

    let zip = build_zip(&[
        ZipSpec {
            name: "bin/",
            method: 0,
            comp_data: &[],
            uncomp_size: 0,
            crc32: 0,
        },
        ZipSpec {
            name: "bin/stored.txt",
            method: 0,
            comp_data: store_plain,
            uncomp_size: store_plain.len() as u32,
            crc32: crc32(store_plain),
        },
        ZipSpec {
            name: "bin/fixed.txt",
            method: 8,
            comp_data: fixed_defl,
            uncomp_size: fixed_plain.len() as u32,
            crc32: crc32(fixed_plain),
        },
        ZipSpec {
            name: "bin/dynamic.txt",
            method: 8,
            comp_data: dyn_defl,
            uncomp_size: dyn_plain.len() as u32,
            crc32: crc32(&dyn_plain),
        },
        ZipSpec {
            name: "bin/deflate_stored_block.txt",
            method: 8,
            comp_data: stored_defl,
            uncomp_size: stored_defl_plain.len() as u32,
            crc32: crc32(stored_defl_plain),
        },
    ]);

    let files = extract_zip(&zip, 1024 * 1024).expect("extract valid zip");
    assert_eq!(files.len(), 4);
    assert_eq!(files[0].name, "bin/stored.txt");
    assert_eq!(files[0].data, store_plain);
    assert_eq!(files[1].name, "bin/fixed.txt");
    assert_eq!(files[1].data, fixed_plain);
    assert_eq!(files[2].name, "bin/dynamic.txt");
    assert_eq!(files[2].data, dyn_plain);
    assert_eq!(files[3].name, "bin/deflate_stored_block.txt");
    assert_eq!(files[3].data, stored_defl_plain);

    // 1. CRC-32 mismatch must be rejected.
    let bad_crc_zip = build_zip(&[ZipSpec {
        name: "corrupt.txt",
        method: 8,
        comp_data: fixed_defl,
        uncomp_size: fixed_plain.len() as u32,
        crc32: crc32(fixed_plain) ^ 1,
    }]);
    assert_eq!(
        extract_zip(&bad_crc_zip, 64 * 1024),
        Err(NsisError::CrcMismatch {
            expected: crc32(fixed_plain) ^ 1,
            actual: crc32(fixed_plain),
        })
    );

    // 2. Path traversal and disallowed separators must be rejected.
    for bad_path in ["../evil.txt", "a/../evil.txt", "/etc/passwd", "\\evil.txt", "a\\b.txt"] {
        let bad_zip = build_zip(&[ZipSpec {
            name: bad_path,
            method: 0,
            comp_data: b"x",
            uncomp_size: 1,
            crc32: crc32(b"x"),
        }]);
        assert_eq!(
            extract_zip(&bad_zip, 64 * 1024),
            Err(NsisError::InvalidPath),
            "expected InvalidPath for {bad_path:?}"
        );
    }

    // 3. Zip bomb rejection: 64 KiB of zeros compressed to 78 bytes, even when header lies about uncomp_size.
    let bomb_defl: &[u8] = &[
        0xed, 0xc1, 0x01, 0x01, 0x00, 0x00, 0x00, 0x80, 0x90, 0xfe, 0xaf, 0xee, 0x08, 0x0a, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x6a,
    ];
    let honest_bomb_zip = build_zip(&[ZipSpec {
        name: "bomb.bin",
        method: 8,
        comp_data: bomb_defl,
        uncomp_size: 65536,
        crc32: 0xd797_8eeb,
    }]);
    assert_eq!(
        extract_zip(&honest_bomb_zip, 4096),
        Err(NsisError::OutputLimitExceeded)
    );

    // Lying header claiming uncomp_size = 100 while DEFLATE expands to 65536 bytes.
    let lying_bomb_zip = build_zip(&[ZipSpec {
        name: "lying_bomb.bin",
        method: 8,
        comp_data: bomb_defl,
        uncomp_size: 100,
        crc32: 0xd797_8eeb,
    }]);
    assert_eq!(
        extract_zip(&lying_bomb_zip, 4096),
        Err(NsisError::OutputLimitExceeded)
    );
}
