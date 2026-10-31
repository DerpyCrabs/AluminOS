use aluminos_derp::native_backend::{Library, BackendError};
use aluminos_filesystem::{resource::ResourceVolume, Filesystem, TransferMode};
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

fn library(editable: bool) -> Library<ResourceVolume> {
    let mut fs = ResourceVolume::empty(1024);
    fs.create_dir("/library").unwrap();
    fs.create_dir("/library/folder").unwrap();
    fs.install_file("/library/folder/notes.txt", b"original").unwrap();
    fs.install_file("/outside.txt", b"outside").unwrap();
    Library::new(fs, "/library", editable).unwrap()
}
#[test]
fn typed_transfer_updates_only_success_revision_and_readers_keep_versions() {
    let mut lib = library(true);
    let old = lib.reader("folder/notes.txt").unwrap();
    let revision = lib.revision();
    lib.transfer_entry("folder", "copied", TransferMode::Copy, false).unwrap();
    assert_eq!(lib.revision(), revision + 1);
    lib.save_text("copied/notes.txt", "changed", None).unwrap();
    lib.transfer_entry("folder", "renamed", TransferMode::Move, false).unwrap();
    assert_eq!(lib.read_text("folder/notes.txt"), Err(BackendError::Missing));
    assert_eq!(lib.read_text("renamed/notes.txt").unwrap().content, "original");
    let mut bytes = [0; 8];
    use aluminos_filesystem::FileReader;
    old.read(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"original");
    let revision = lib.revision();
    assert_eq!(lib.transfer_entry("renamed", "copied", TransferMode::Move, false), Err(BackendError::Conflict));
    assert_eq!(lib.revision(), revision);
    for path in ["", "/outside.txt", "../outside.txt", "folder/../file"] {
        assert_eq!(lib.transfer_entry("renamed", path, TransferMode::Move, true), Err(BackendError::Path));
        assert_eq!(lib.revision(), revision);
    }
    let mut readonly = library(false);
    assert_eq!(readonly.transfer_entry("folder", "copied", TransferMode::Copy, false), Err(BackendError::ReadOnly));
    assert_eq!(readonly.revision(), 1);
}
#[test]
fn every_transfer_admission_allocation_rejects_without_revision_or_namespace_change() {
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let mut reached = false;
        let mut rejected = 0;
        for allocation in 1..64 {
            let mut lib = library(true);
            let old = lib.reader("folder/notes.txt").unwrap();
            FAIL_AT.with(|v| v.set(allocation));
            let result = lib.transfer_entry("folder", "copied", mode, false);
            let left = FAIL_AT.with(|v| v.replace(0));
            if left != 0 { result.unwrap(); reached = true; break; }
            rejected += 1;
            assert_eq!(result, Err(BackendError::Capacity));
            assert_eq!(lib.revision(), 1);
            assert_eq!(lib.read_text("folder/notes.txt").unwrap().content, "original");
            assert_eq!(lib.entry("copied"), Err(BackendError::Missing));
            lib.transfer_entry("folder", "copied", mode, false).unwrap();
            assert_eq!(lib.revision(), 2);
            drop(lib);
            use aluminos_filesystem::FileReader;
            let mut bytes = [0; 8]; old.read(0, &mut bytes).unwrap();
            assert_eq!(&bytes, b"original");
        }
        assert!(reached && rejected >= 6);
    }
}
