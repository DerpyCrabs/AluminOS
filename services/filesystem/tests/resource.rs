use aluminos_filesystem::{
    AtomicCreate, AtomicReplace, Error, FileReader, Filesystem, NodeKind, ReadSnapshot,
    resource::ResourceVolume,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
thread_local! {static FAIL_AT:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject() -> bool {
    FAIL_AT
        .try_with(|value| {
            let n = value.get();
            if n == 0 {
                return false;
            }
            value.set(n - 1);
            n == 1
        })
        .unwrap_or(false)
}
// SAFETY: forwards exact allocation layouts and pointers to System, except one armed rejection.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.alloc(l) }
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.realloc(p, l, n) }
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
static ORIGINAL: &[u8] = b"original static resource";
fn fs() -> ResourceVolume {
    let mut fs = ResourceVolume::empty(1024);
    fs.create_dir("/folder").unwrap();
    fs.install_file("/folder/file", ORIGINAL).unwrap();
    fs
}
fn read(reader: &impl FileReader) -> Vec<u8> {
    let mut out = vec![0; reader.len() as usize];
    assert_eq!(reader.read(0, &mut out).unwrap(), out.len());
    out
}
#[test]
fn static_open_is_allocation_free_and_versions_survive_all_mutations_and_drop() {
    let mut fs = fs();
    FAIL_AT.with(|v| v.set(1));
    let old = fs.read_snapshot("/folder/file");
    let left = FAIL_AT.with(|v| v.replace(0));
    assert_eq!(left, 1);
    let old = old.unwrap();
    assert_eq!(old.bytes().as_ptr(), ORIGINAL.as_ptr());
    fs.write("/folder/file", 0, b"NEW").unwrap();
    let changed = fs.read_snapshot("/folder/file").unwrap();
    fs.truncate("/folder/file", 2).unwrap();
    let shortened = fs.read_snapshot("/folder/file").unwrap();
    fs.replace_file("/folder/file", b"replacement".to_vec())
        .unwrap();
    let replacement = fs.read_snapshot("/folder/file").unwrap();
    fs.remove("/folder/file").unwrap();
    fs.create_file("/folder/file").unwrap();
    drop(fs);
    assert_eq!(read(&old), ORIGINAL);
    assert_eq!(read(&changed), b"NEWginal static resource");
    assert_eq!(read(&shortened), b"NE");
    assert_eq!(read(&replacement), b"replacement");
    let mut tail = [0; 4];
    assert_eq!(replacement.read(9, &mut tail).unwrap(), 2);
    assert_eq!(&tail[..2], b"nt");
    assert_eq!(old.read(u64::MAX, &mut tail), Ok(0));
}
#[test]
fn each_create_allocation_rejection_preserves_namespace_and_exact_owned_payload() {
    for operation in 0..4 {
        let mut reached = false;
        let mut rejected = 0;
        for allocation in 1..24 {
            let mut fs = ResourceVolume::empty(1024);
            let payload = b"owned creation".to_vec();
            let pointer = payload.as_ptr();
            FAIL_AT.with(|v| v.set(allocation));
            let result = match operation {
                0 => fs.create_file("/new"),
                1 => fs.create_dir("/new"),
                2 => fs.install_file("/new", ORIGINAL),
                _ => fs.create_file_with("/new", payload).map_err(|e| {
                    assert_eq!(e.bytes.as_ptr(), pointer);
                    assert_eq!(e.bytes, b"owned creation");
                    e.error
                }),
            };
            let left = FAIL_AT.with(|v| v.replace(0));
            if left != 0 {
                result.unwrap();
                reached = true;
                break;
            }
            rejected += 1;
            assert_eq!(result, Err(Error::NoSpace));
            assert_eq!(fs.metadata("/new"), Err(Error::NotFound));
            assert!(fs.read_dir("/").unwrap().is_empty());
            fs.create_file_with("/new", b"retry".to_vec()).unwrap();
            assert_eq!(read(&fs.read_snapshot("/new").unwrap()), b"retry");
        }
        assert!(reached);
        assert!(rejected >= 2);
    }
}
#[test]
fn every_overlay_allocation_failure_preserves_static_and_owned_current_versions() {
    for owned in [false, true] {
        for operation in 0..3 {
            let mut reached = false;
            for allocation in 1..24 {
                let mut fs = fs();
                if owned {
                    fs.replace_file("/folder/file", ORIGINAL.to_vec()).unwrap();
                }
                let before = fs.read_snapshot("/folder/file").unwrap();
                let pointer = before.bytes().as_ptr();
                let payload = b"replacement".to_vec();
                let replacement_pointer = payload.as_ptr();
                FAIL_AT.with(|v| v.set(allocation));
                let result = match operation {
                    0 => fs.write("/folder/file", 30, b"tail").map(|_| ()),
                    1 => fs.truncate("/folder/file", 40),
                    _ => fs.replace_file("/folder/file", payload).map_err(|e| {
                        assert_eq!(e.bytes.as_ptr(), replacement_pointer);
                        e.error
                    }),
                };
                let left = FAIL_AT.with(|v| v.replace(0));
                assert_eq!(read(&before), ORIGINAL);
                if left != 0 {
                    result.unwrap();
                    reached = true;
                    break;
                }
                assert_eq!(result, Err(Error::NoSpace));
                let current = fs.read_snapshot("/folder/file").unwrap();
                assert_eq!(current.bytes().as_ptr(), pointer);
                assert_eq!(read(&current), ORIGINAL);
                fs.write("/folder/file", 0, b"retry").unwrap();
                assert_eq!(
                    &read(&fs.read_snapshot("/folder/file").unwrap())[..5],
                    b"retry"
                );
                assert_eq!(read(&before), ORIGINAL);
            }
            assert!(reached);
        }
    }
}
#[test]
fn listing_is_sorted_owned_and_fallible_without_mutation() {
    let mut fs = fs();
    fs.install_file("/folder/z", b"z").unwrap();
    fs.install_file("/folder/a", b"a").unwrap();
    let mut reached = false;
    for allocation in 1..24 {
        FAIL_AT.with(|v| v.set(allocation));
        let result = fs.read_dir("/folder");
        let left = FAIL_AT.with(|v| v.replace(0));
        if left != 0 {
            let entries = result.unwrap();
            assert_eq!(
                entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
                ["a", "file", "z"]
            );
            fs.remove("/folder/a").unwrap();
            assert_eq!(entries[0].name, "a");
            reached = true;
            break;
        }
        assert_eq!(result, Err(Error::NoSpace));
        assert_eq!(fs.metadata("/folder/a").unwrap().len, 1);
    }
    assert!(reached);
}
#[test]
fn root_paths_sparse_writes_and_admission_match_filesystem_contract() {
    let mut fs = ResourceVolume::empty(64);
    assert_eq!(fs.metadata("/").unwrap().kind, NodeKind::Directory);
    assert!(fs.read_dir("/").unwrap().is_empty());
    assert_eq!(fs.create_dir("/"), Err(Error::AlreadyExists));
    assert_eq!(fs.remove("/"), Err(Error::RootRemoval));
    for path in ["", "relative", "//x", "/x/", "/./x", "/../x", "/x\0"] {
        assert_eq!(fs.create_file(path), Err(Error::InvalidPath));
    }
    assert_eq!(fs.create_file("/absent/child"), Err(Error::NotFound));
    fs.create_file("/file").unwrap();
    assert_eq!(fs.create_file("/file/child"), Err(Error::NotDirectory));
    assert_eq!(fs.install_file("/file", b"x"), Err(Error::AlreadyExists));
    fs.write("/file", 3, b"x").unwrap();
    assert_eq!(read(&fs.read_snapshot("/file").unwrap()), b"\0\0\0x");
    fs.truncate("/file", 6).unwrap();
    assert_eq!(read(&fs.read_snapshot("/file").unwrap()), b"\0\0\0x\0\0");
    FAIL_AT.with(|v| v.set(1));
    let noop = fs.write("/file", u64::MAX, b"");
    let same = fs.truncate("/file", 6);
    let overflow = fs.write("/file", u64::MAX, b"x");
    let large = fs.truncate("/file", 65);
    let left = FAIL_AT.with(|v| v.replace(0));
    assert_eq!(left, 1);
    assert_eq!(noop, Ok(0));
    assert_eq!(same, Ok(()));
    assert_eq!(overflow, Err(Error::FileTooLarge));
    assert_eq!(large, Err(Error::FileTooLarge));
    fs.create_dir("/dir").unwrap();
    fs.create_file("/dir/child").unwrap();
    assert_eq!(fs.remove("/dir"), Err(Error::DirectoryNotEmpty));
    assert_eq!(fs.read_snapshot("/dir").err(), Some(Error::IsDirectory));
    assert_eq!(fs.read_dir("/file"), Err(Error::NotDirectory));
}

#[test]
fn owned_creation_and_replacement_move_payloads_and_invalid_creation_returns_them() {
    let mut fs = ResourceVolume::empty(1024);
    let payload = b"owned no copy".to_vec();
    let pointer = payload.as_ptr();
    fs.create_file_with("/new", payload).unwrap();
    let reader = fs.read_snapshot("/new").unwrap();
    assert_eq!(reader.bytes().as_ptr(), pointer);
    let replacement = b"new no copy".to_vec();
    let pointer = replacement.as_ptr();
    fs.replace_file("/new", replacement).unwrap();
    assert_eq!(fs.read_snapshot("/new").unwrap().bytes().as_ptr(), pointer);
    assert_eq!(read(&reader), b"owned no copy");
    let payload = b"rejected".to_vec();
    let pointer = payload.as_ptr();
    let error = fs.create_file_with("/new", payload).unwrap_err();
    assert_eq!(error.error, Error::AlreadyExists);
    assert_eq!(error.bytes.as_ptr(), pointer);
    assert_eq!(read(&fs.read_snapshot("/new").unwrap()), b"new no copy");
}
#[test]
fn empty_volume_and_virtual_root_queries_allocate_nothing() {
    FAIL_AT.with(|v| v.set(1));
    let mut fs = ResourceVolume::empty(usize::MAX);
    let meta = fs.metadata("/");
    let listing = fs.read_dir("/");
    let removal = fs.remove("/");
    let left = FAIL_AT.with(|v| v.replace(0));
    assert_eq!(left, 1);
    assert_eq!(meta.unwrap().kind, NodeKind::Directory);
    assert!(listing.unwrap().is_empty());
    assert_eq!(removal, Err(Error::RootRemoval));
}

#[test]
fn transfer_tree_is_atomic_and_preserves_immutable_payload_leases() {
    use aluminos_filesystem::{AtomicTransfer, TransferMode};
    let mut fs = fs();
    fs.create_dir("/folder/nested").unwrap();
    fs.create_file_with("/folder/nested/owned", b"owned".to_vec()).unwrap();
    let original = fs.read_snapshot("/folder/file").unwrap();
    let owned = fs.read_snapshot("/folder/nested/owned").unwrap();
    fs.transfer("/folder", "/copy", TransferMode::Copy, false).unwrap();
    let copied = fs.read_snapshot("/copy/nested/owned").unwrap();
    assert_eq!(copied.bytes().as_ptr(), owned.bytes().as_ptr());
    assert_eq!(fs.read_snapshot("/copy/file").unwrap().bytes().as_ptr(), ORIGINAL.as_ptr());
    fs.write("/copy/nested/owned", 0, b"NEW").unwrap();
    assert_eq!(owned.bytes(), b"owned");
    fs.transfer("/folder", "/moved", TransferMode::Move, false).unwrap();
    assert_eq!(fs.metadata("/folder"), Err(Error::NotFound));
    assert_eq!(fs.read_dir("/moved").unwrap().len(), 2);
    fs.transfer("/copy", "/moved", TransferMode::Move, true).unwrap();
    assert_eq!(fs.metadata("/copy"), Err(Error::NotFound));
    assert_eq!(fs.read_snapshot("/moved/nested/owned").unwrap().bytes(), b"NEWed");
    drop(fs);
    assert_eq!(original.bytes(), ORIGINAL);
    assert_eq!(owned.bytes(), b"owned");
    assert_eq!(copied.bytes(), b"owned");
}

#[test]
fn transfer_rejects_roots_overlaps_missing_parents_and_conflicts_without_change() {
    use aluminos_filesystem::{AtomicTransfer, TransferMode};
    let mut fs = fs();
    fs.install_file("/other", b"other").unwrap();
    let before = fs.read_dir("/").unwrap();
    for (source, destination, expected) in [
        ("/", "/copy", Error::RootRemoval),
        ("/folder", "/", Error::RootRemoval),
        ("/folder", "/folder", Error::InvalidPath),
        ("/folder", "/folder/child", Error::InvalidPath),
        ("/folder/file", "/folder", Error::InvalidPath),
        ("/folder", "/missing/copy", Error::NotFound),
        ("/folder", "/other/copy", Error::NotDirectory),
        ("/folder", "/other", Error::AlreadyExists),
        ("/missing", "/copy", Error::NotFound),
        ("/folder", "/bad/../copy", Error::InvalidPath),
    ] {
        assert_eq!(fs.transfer(source, destination, TransferMode::Move, false), Err(expected));
        assert_eq!(fs.read_dir("/").unwrap(), before);
        assert_eq!(fs.read_snapshot("/folder/file").unwrap().bytes(), ORIGINAL);
    }
}

#[test]
fn every_transfer_allocation_failure_preserves_namespace_and_reader_identity_then_retry() {
    use aluminos_filesystem::{AtomicTransfer, TransferMode};
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let mut rejected = 0;
        let mut reached = false;
        for allocation in 1..64 {
            let mut fs = fs();
            fs.create_file_with("/folder/owned", b"owned".to_vec()).unwrap();
            fs.create_dir("/target").unwrap();
            fs.install_file("/target/old", b"old target").unwrap();
            let before = fs.read_dir("/").unwrap();
            let source = fs.read_snapshot("/folder/owned").unwrap();
            let replaced = fs.read_snapshot("/target/old").unwrap();
            FAIL_AT.with(|v| v.set(allocation));
            let result = fs.transfer("/folder", "/target", mode, true);
            let left = FAIL_AT.with(|v| v.replace(0));
            if left != 0 {
                result.unwrap();
                reached = true;
                break;
            }
            rejected += 1;
            assert_eq!(result, Err(Error::NoSpace));
            assert_eq!(fs.read_dir("/").unwrap(), before);
            assert_eq!(fs.read_snapshot("/folder/owned").unwrap().bytes().as_ptr(), source.bytes().as_ptr());
            assert_eq!(fs.read_snapshot("/target/old").unwrap().bytes().as_ptr(), replaced.bytes().as_ptr());
            fs.transfer("/folder", "/target", mode, true).unwrap();
            assert_eq!(fs.read_snapshot("/target/owned").unwrap().bytes().as_ptr(), source.bytes().as_ptr());
            assert_eq!(fs.metadata("/target/old"), Err(Error::NotFound));
            assert_eq!(replaced.bytes(), b"old target");
        }
        assert!(reached);
        assert!(rejected >= 4);
    }
}

#[test]
fn transfer_uses_component_boundaries_and_replaces_whole_destination_tree() {
    use aluminos_filesystem::{AtomicTransfer, TransferMode};
    let mut fs = fs();
    fs.create_dir("/folder2").unwrap();
    fs.install_file("/folder2/untouched", b"sibling").unwrap();
    fs.create_dir("/target").unwrap();
    fs.create_dir("/target/nested").unwrap();
    fs.install_file("/target/nested/old", b"retained").unwrap();
    let old = fs.read_snapshot("/target/nested/old").unwrap();
    fs.transfer("/folder/file", "/target", TransferMode::Copy, true).unwrap();
    assert_eq!(fs.read_snapshot("/target").unwrap().bytes().as_ptr(), ORIGINAL.as_ptr());
    assert_eq!(fs.metadata("/target/nested/old"), Err(Error::NotDirectory));
    fs.transfer("/folder", "/名前", TransferMode::Move, false).unwrap();
    assert_eq!(fs.read_snapshot("/名前/file").unwrap().bytes(), ORIGINAL);
    assert_eq!(fs.read_snapshot("/folder2/untouched").unwrap().bytes(), b"sibling");
    drop(fs);
    assert_eq!(old.bytes(), b"retained");
}
