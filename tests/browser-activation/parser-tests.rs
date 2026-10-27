#[cfg(test)] mod tests {
    use super::archive;
    const MAX_FILE:usize=2*1024*1024;
    fn parse(bytes:&[u8])->Result<Vec<archive::File<'_>>,archive::Error> {archive::parse(bytes,96,MAX_FILE)}
    fn bundle(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name);
        h[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        h[148..156].fill(b' '); h[156]=b'0'; h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum:u32 = h.iter().map(|&b|u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h.extend_from_slice(data); h.resize(h.len().div_ceil(512)*512+1024,0); h
    }
    #[test] fn imports_real_maximum_and_absolute_path() {
        let b=bundle(b"res/fonts/large.ttf", &vec![7;1_997_612]);
        let files=parse(&b).unwrap(); assert_eq!(files[0].path(),"/res/fonts/large.ttf");
        assert_eq!(files[0].bytes().len(),1_997_612);
    }
    #[test] fn rejects_truncation_corruption_and_nonzero_trailer() {
        let b=bundle(b"res/a",b"abc");
        for length in [0,511,512,1023,b.len()-1] {assert!(parse(&b[..length]).is_err());}
        let mut c=b.clone(); c[0]^=1; assert!(parse(&c).is_err());
        let mut c=b; *c.last_mut().unwrap()=1; assert!(parse(&c).is_err());
    }
    #[test] fn rejects_noncanonical_and_duplicate_paths() {
        for p in [b"../a".as_slice(),b"/res/a",b"res//a",b"res/./a",b"res/../a",b"res/a/"] {
            assert!(parse(&bundle(p,b"x")).is_err());
        }
        let mut b=bundle(b"res/a",b"x"); b.truncate(b.len()-1024);
        b.extend(bundle(b"res/a",b"y")); assert!(parse(&b).is_err());
    }
    #[test] fn rejects_oversized_and_nonregular_members() {
        assert!(parse(&bundle(b"res/a",&vec![0;MAX_FILE+1])).is_err());
        let mut b=bundle(b"res/a",b"x"); b[156]=b'2'; b[148..156].fill(b' ');
        let sum:u32=b[..512].iter().map(|&v|u32::from(v)).sum();
        b[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        assert!(parse(&b).is_err());
    }
}
#[test] fn frozen_bundle_if_supplied() {
    if let Ok(path)=std::env::var("ALUMINOS_RESOURCE_TAR") {
        let bytes=std::fs::read(path).unwrap();
        let files=archive::parse(&bytes,96,2*1024*1024).unwrap();
        assert_eq!(files.len(),77);
        assert_eq!(files.iter().map(|f|f.bytes().len()).sum::<usize>(),6_562_808);
        assert_eq!(files.iter().map(|f|f.bytes().len()).max(),Some(1_997_612));
        assert!(files.iter().any(|f|f.path()=="/res/fonts.conf"));
    }
}
