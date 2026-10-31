# Filesystem foundation

`aluminos-filesystem` is a dependency-free `no_std` + `alloc` library with
`#![forbid(unsafe_code)]`. It provides the object-safe `Filesystem` trait and
`RamFilesystem::new(max_file_len: usize)`. It requires a working global allocator
before construction or use. Both kernels now exercise CRUD through the real
bootstrap heap; see `audits/2026-10-26-filesystem-memory-matrix.md` at the repo root.

```rust
use aluminos_filesystem::{Filesystem, RamFilesystem};

let mut fs = RamFilesystem::new(1024 * 1024);
fs.create_dir("/notes").unwrap();
fs.create_file("/notes/today").unwrap();
fs.write("/notes/today", 0, b"hello").unwrap();
let mut bytes = [0; 5];
assert_eq!(fs.read("/notes/today", 0, &mut bytes).unwrap(), 5);
```

The calls are `create_file`, `create_dir`, `metadata`, `read_dir`, `read`, `write`,
`truncate`, and `remove`. All take `&mut self`, including reads, allowing a future
backend to perform device I/O and update caches. Offsets and file metadata lengths
are `u64`; transfer lengths are bounded by the caller's slice. `Metadata` contains
`NodeKind` and `len`; directory length is zero. `DirectoryEntry` is an owned
name/metadata snapshot, and listings return immediate children sorted by name.

Paths must be absolute UTF-8, with no NUL, empty, `.` or `..` components, doubled
slashes, or trailing slash (except root `/`). No normalization is performed.
Paths resolve on each call: removal and recreation at the same path selects a new
file; there are no stable handles, descriptors, or retained inode identities.
Creation requires an existing directory parent. Removal is nonrecursive, rejects
nonempty directories, and cannot remove root.

Reads at/past EOF return zero; shorter reads leave the remaining output untouched.
RAM writes complete the entire input or fail, but callers must honor the returned
count because another backend may write partially. Empty writes validate the file
but do not grow it, even with an offset past EOF. Sparse writes and growing
truncation zero-fill gaps; shrinking truncation discards bytes. The RAM per-file
limit is checked before mutation; offset overflow is `FileTooLarge`.

Storage is a `BTreeMap<String, Node>` with owned byte vectors. Every byte disappears
when the instance is dropped or the machine restarts. Sparse gaps consume RAM;
the per-file bound is not a global memory quota. File vector growth uses fallible
reservation (`NoSpace`); map and creation-path allocation failures follow the
global allocator's normal failure policy. Directory snapshots reserve entries and
owned names fallibly. This is not an OOM-recovery guarantee.

## Future ext4 backend

A future `Ext4Filesystem<D>` can implement `Filesystem` over a device-class block
trait owned by the device layer. That lower trait should define block geometry,
bounded block reads/writes, errors, and flushing. It is deliberately not invented
here before a block device exists. App callers keep using these same filesystem
calls. Backend-specific construction opens the device and validates the format;
caches and inode lookup remain private to that backend. `ReadOnly`, `Io`, and
`NoSpace` are available at the filesystem boundary.

No call currently promises crash durability. Flush/barrier policy and an explicit
durability API, if needed, must be designed with the device backend. UTF-8 paths
are the app-facing subset even if an on-disk format permits arbitrary byte names.
This crate implements no ext4 parsing, allocation, recovery, or journal semantics
and makes no ext4 correctness claim. Permissions, namespaces, watchers, daemon
protocols, POSIX descriptors and errno are outside this foundation.

## Focused evidence

Tests were written before implementation; the initial run failed on missing API
imports. After implementation, all four integration tests passed: CRUD and owned
snapshots; offsets/EOF/sparse writes/truncate/bounds; hierarchy and errors; and
substitution with an independent backend through `&mut dyn Filesystem`.

All checks ran with `nightly-2026-10-26` in the isolated spark-2 directory
`/home/crab/Projects/AluminOS-runs/filesystem.VWMKDMY0`:

- `cargo +nightly-2026-10-26 test` — 4 integration tests passed.
- `cargo +nightly-2026-10-26 build --lib --target x86_64-unknown-none` — passed.
- `cargo +nightly-2026-10-26 build --lib --target aarch64-unknown-none` — passed.

There were no local builds, QEMU runs or runtime filesystem tests. Library target
compilation does not establish allocator availability or a booted filesystem.

## Resource-backed native volume

`resource::ResourceVolume::empty(max_file_len)` is an additive volatile backend
with a virtual root and a sorted, fallibly reserved namespace. Composition may
`install_file(path, static_bytes)` after authenticating the resource; the volume
itself does not authenticate inputs. Parent directories must already exist.
Static bytes remain borrowed. `ReadSnapshot` acquisition allocates and copies
nothing, and retained versions survive write, truncate, atomic replacement,
removal, recreation and destruction of the volume.

Writes stage a private Vec and fallible Arc before publishing an overlay.
`AtomicCreate::create_file_with` reserves the path, namespace and ownership record
before inserting. It and `AtomicReplace` move owned bytes without copying and
return the exact caller Vec on rejection. Failed operations preserve current
names and bytes and remain retryable. This backend does not change the existing
RAM/BTree creation policy or provide recursive deletion or durability.

Spark3 verification used `nightly-2026-10-26`, package `aluminos-filesystem`,
`--offline --locked --target-dir target/derp-tests -j8` in
`/home/crab/Projects/AluminOS-apps-20261031-c2806582`. The initial missing-API red,
seven resource tests (including rejection at each allocation), preceding full
filesystem run and source policy output are retained in ignored
`artifacts/derp/native-volume-{red01,green02,filesystem01,policy02}.log`.
These are component checks, not populated-app or guest-rendering acceptance.


`AtomicTransfer::transfer(source, destination, Copy|Move, replace)` is optional.
ResourceVolume transfers complete trees to an existing parent and replaces the
whole destination tree only when requested. Root, identical and overlapping
paths are rejected. It constructs a fully owned sorted namespace draft before
one allocation-free publication; rejected capacity leaves names and payload
identities unchanged. Copies share static/Arc payloads, and later writes detach.
Opened source and replaced destination readers retain their bytes after transfer
and volume destruction. This does not yet install app rename or clipboard jobs.

The Spark3 package test run `native-transfer-green02.log` covers all filesystem
integration tests, including four new transfer tests and allocation rejection
at every draft allocation followed by a successful retry. Retained logs under
`artifacts/derp/` include `native-transfer-red01.log` (remote PATH setup),
`red02.log` (missing API), and `green01.log` (overstrict test allocation-count
lower bound; ownership checks passed). No guest was started for this component.
