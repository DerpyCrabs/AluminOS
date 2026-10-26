use aluminos_filesystem::{Error, Filesystem, NodeKind, RamFilesystem};

#[test]
fn crud_and_owned_directory_snapshot() {
    let mut fs = RamFilesystem::new(64);
    assert_eq!(fs.metadata("/").unwrap().kind, NodeKind::Directory);
    fs.create_dir("/docs").unwrap();
    fs.create_file("/docs/note").unwrap();
    assert_eq!(fs.write("/docs/note", 0, b"hello").unwrap(), 5);
    let mut buf = [0; 8];
    assert_eq!(fs.read("/docs/note", 0, &mut buf).unwrap(), 5);
    assert_eq!(&buf[..5], b"hello");
    assert_eq!(fs.metadata("/docs/note").unwrap().len, 5);
    let snapshot = fs.read_dir("/docs").unwrap();
    assert_eq!(snapshot[0].name, "note");
    assert_eq!(snapshot[0].metadata.kind, NodeKind::File);
    fs.remove("/docs/note").unwrap();
    assert_eq!(fs.metadata("/docs/note"), Err(Error::NotFound));
    assert_eq!(snapshot[0].metadata.len, 5);
    fs.remove("/docs").unwrap();
    assert!(fs.read_dir("/").unwrap().is_empty());
}

#[test]
fn offsets_eof_sparse_writes_and_truncate() {
    let mut fs = RamFilesystem::new(8);
    fs.create_file("/f").unwrap();
    fs.write("/f", 3, b"ab").unwrap();
    let mut buf = [9; 8];
    assert_eq!(fs.read("/f", 0, &mut buf).unwrap(), 5);
    assert_eq!(buf, [0, 0, 0, b'a', b'b', 9, 9, 9]);
    fs.write("/f", 4, b"X").unwrap();
    assert_eq!(fs.read("/f", 4, &mut buf[..2]).unwrap(), 1);
    assert_eq!(buf[0], b'X');
    assert_eq!(fs.read("/f", 5, &mut buf).unwrap(), 0);
    assert_eq!(fs.read("/f", u64::MAX, &mut buf).unwrap(), 0);
    assert_eq!(fs.write("/f", u64::MAX, b"").unwrap(), 0);
    assert_eq!(fs.write("/f", u64::MAX, b"x"), Err(Error::FileTooLarge));
    assert_eq!(fs.write("/f", 8, b"x"), Err(Error::FileTooLarge));
    assert_eq!(fs.truncate("/f", 9), Err(Error::FileTooLarge));
    assert_eq!(fs.metadata("/f").unwrap().len, 5);
    fs.truncate("/f", 2).unwrap();
    fs.truncate("/f", 8).unwrap();
    assert_eq!(fs.read("/f", 0, &mut buf).unwrap(), 8);
    assert_eq!(buf, [0; 8]);
}

#[test]
fn hierarchy_and_validation_errors() {
    let mut fs = RamFilesystem::new(32);
    for path in [
        "", "relative", "//", "/a/", "/a//b", "/.", "/..", "/a/../b", "/a\0b",
    ] {
        assert_eq!(fs.create_file(path), Err(Error::InvalidPath), "{path:?}");
    }
    assert_eq!(fs.create_file("/missing/f"), Err(Error::NotFound));
    fs.create_file("/f").unwrap();
    assert_eq!(fs.create_dir("/f/a"), Err(Error::NotDirectory));
    assert_eq!(fs.metadata("/f/a"), Err(Error::NotDirectory));
    assert_eq!(fs.create_file("/f"), Err(Error::AlreadyExists));
    assert_eq!(fs.create_dir("/"), Err(Error::AlreadyExists));
    assert_eq!(fs.remove("/"), Err(Error::RootRemoval));
    assert_eq!(fs.read_dir("/f"), Err(Error::NotDirectory));
    assert_eq!(fs.write("/", 0, b"x"), Err(Error::IsDirectory));
    assert_eq!(fs.read("/", 0, &mut []), Err(Error::IsDirectory));
    assert_eq!(fs.truncate("/", 0), Err(Error::IsDirectory));
    fs.create_dir("/d").unwrap();
    fs.create_dir("/d/sub").unwrap();
    fs.create_file("/d/z").unwrap();
    fs.create_file("/d/a").unwrap();
    fs.create_file("/d/sub/hidden").unwrap();
    let entries = fs.read_dir("/d").unwrap();
    assert_eq!(
        entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["a", "sub", "z"]
    );
    assert_eq!(fs.remove("/d"), Err(Error::DirectoryNotEmpty));
    assert_eq!(fs.remove("/absent"), Err(Error::NotFound));
}

#[test]
fn backend_substitution_through_the_same_caller() {
    use aluminos_filesystem::{DirectoryEntry, Metadata, Result};
    // Independent read-only backend: caller has no RAM implementation dependency.
    struct Fixed;
    impl Filesystem for Fixed {
        fn create_file(&mut self, _: &str) -> Result<()> {
            Err(Error::ReadOnly)
        }
        fn create_dir(&mut self, _: &str) -> Result<()> {
            Err(Error::ReadOnly)
        }
        fn metadata(&mut self, _: &str) -> Result<Metadata> {
            Ok(Metadata {
                kind: NodeKind::File,
                len: 2,
            })
        }
        fn read_dir(&mut self, _: &str) -> Result<Vec<DirectoryEntry>> {
            Err(Error::NotDirectory)
        }
        fn read(&mut self, _: &str, offset: u64, output: &mut [u8]) -> Result<usize> {
            let source = b"ok";
            let start = offset.min(2) as usize;
            let count = output.len().min(2 - start);
            output[..count].copy_from_slice(&source[start..start + count]);
            Ok(count)
        }
        fn write(&mut self, _: &str, _: u64, _: &[u8]) -> Result<usize> {
            Err(Error::ReadOnly)
        }
        fn truncate(&mut self, _: &str, _: u64) -> Result<()> {
            Err(Error::ReadOnly)
        }
        fn remove(&mut self, _: &str) -> Result<()> {
            Err(Error::ReadOnly)
        }
    }
    fn consume(fs: &mut dyn Filesystem) {
        let mut bytes = [0; 2];
        assert_eq!(fs.read("/f", 0, &mut bytes).unwrap(), 2);
        assert_eq!(&bytes, b"ok");
        assert_eq!(fs.metadata("/f").unwrap().len, 2);
    }
    let mut ram = RamFilesystem::new(2);
    ram.create_file("/f").unwrap();
    ram.write("/f", 0, b"ok").unwrap();
    consume(&mut ram);
    consume(&mut Fixed);
}
