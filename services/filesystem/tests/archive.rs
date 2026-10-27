use aluminos_filesystem::archive::{parse, Error};

fn member(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut h = vec![0; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    checksum(&mut h);
    h.extend_from_slice(bytes);
    h.resize(h.len().next_multiple_of(512), 0);
    h
}
fn checksum(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u32 = h[..512].iter().map(|v| *v as u32).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}
fn finish(mut b: Vec<u8>) -> Vec<u8> { b.extend([0; 1024]); b }

#[test]
fn owned_paths_borrow_real_payloads_and_preserve_empty_files() {
    let mut b = member("res/fonts/a.ttf", b"actual font bytes");
    b.extend(member("res/empty", b""));
    let b = finish(b);
    let files = parse(&b, 2, 100).unwrap();
    assert_eq!(files[0].path(), "/res/fonts/a.ttf");
    assert_eq!(files[0].bytes(), b"actual font bytes");
    assert_eq!(files[0].bytes().as_ptr(), b[512..].as_ptr());
    assert_eq!(files[1].bytes(), b"");
    assert_eq!(parse(&b, 1, 100).err(), Some(Error::Limit));
    assert_eq!(parse(&b, 2, 1).err(), Some(Error::Limit));
}

#[test]
fn malformed_or_escaping_archives_never_produce_partial_results() {
    for name in ["/absolute", "../escape", "res/../escape", "res//file", "res/./file", "res/"] {
        assert_eq!(parse(&finish(member(name, b"a")), 8, 100).err(), Some(Error::Path));
    }
    let valid = finish(member("res/file", b"data"));
    for end in [0, 511, 512, 1024, 1536, valid.len()-1] {
        assert!(parse(&valid[..end], 8, 100).is_err(), "prefix {end}");
    }
    let mut duplicate = member("res/file", b"a");
    duplicate.extend(member("res/file", b"b"));
    assert_eq!(parse(&finish(duplicate), 8, 100).err(), Some(Error::Duplicate));
    let mut bad = valid.clone(); bad[0] ^= 1;
    assert_eq!(parse(&bad, 8, 100).err(), Some(Error::Checksum));
    let mut bad = valid.clone(); bad[156] = b'2'; checksum(&mut bad);
    assert_eq!(parse(&bad, 8, 100).err(), Some(Error::Format));
    let mut bad = valid.clone(); bad[124] = 0x80; checksum(&mut bad);
    assert_eq!(parse(&bad, 8, 100).err(), Some(Error::Format));
    let mut bad = valid; bad[1536] = 1;
    assert_eq!(parse(&bad, 8, 100).err(), Some(Error::Format));
}

#[test]
fn prefix_field_and_checked_header_size() {
    let mut b = member("file", b"a");
    b[345..354].copy_from_slice(b"res/fonts"); checksum(&mut b);
    assert_eq!(parse(&finish(b), 1, 1).unwrap()[0].path(), "/res/fonts/file");
    let mut b = member("file", b"a");
    b[124..136].copy_from_slice(b"77777777777\0"); checksum(&mut b);
    assert!(parse(&finish(b), 1, usize::MAX).is_err());
}

#[test]
fn authentic_browser_bundle_when_supplied() {
    let Ok(path) = std::env::var("ALUMINOS_RESOURCE_ARCHIVE") else { return };
    let bytes = std::fs::read(path).unwrap();
    let files = parse(&bytes, 128, 2 * 1024 * 1024).unwrap();
    assert_eq!(files.len(), 77);
    assert_eq!(files.iter().map(|f| f.bytes().len()).sum::<usize>(), 6_562_808);
    assert!(files.iter().any(|f| f.path() == "/res/fonts.conf"));
    assert!(files.iter().any(|f| f.path() == "/res/themes/Default.ini"));
}
