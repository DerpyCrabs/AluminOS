# ADR-0007: Direct-call filesystem interface and RAM foundation

Status: IMPLEMENTED as a library foundation; not boot integration or milestone acceptance.

The filesystem starts as `services/filesystem` (`aluminos-filesystem`), a native
Rust `no_std` + `alloc` crate with no dependencies, architecture conditionals or
unsafe code. The kernel currently has no allocator for this service; construction
and use must wait for an allocator supplied by integration. This work does not
change boot gates, hack expiries, or memory-takeover acceptance.

The object-safe `Filesystem` trait exposes file/directory creation, metadata,
immediate-child listing, offset reads and writes, truncate, and nonrecursive
removal. Calls use exclusive borrowing, including reads, to accommodate future
I/O and mutable backend caches. App-facing offsets are `u64`; transfer buffers
bound each read/write. A backend may return short writes. Extending a file exposes
zero-filled gaps. There are no descriptors, errno translation, daemon messages,
or POSIX compatibility layer.

Canonical absolute UTF-8 paths identify entries only for the duration of each
call. They reject NUL, repeated/trailing separators and dot components. Deletion
and recreation at the same path changes the selected object; there are no open
handles or lifetime guarantees across calls. Metadata and directory listings are
owned snapshots. Root exists from construction and cannot be removed. Directories
must be empty before removal. Listings are sorted by name.

`RamFilesystem` owns a `BTreeMap` of paths to directories or byte vectors. A
constructor-supplied maximum file length bounds offset growth and truncation;
it is not a total heap quota. Sparse gaps allocate real zero-filled RAM. Vector
growth reports reservation failure; other allocation failures retain the normal
allocator policy. This straightforward implementation prioritizes a usable
foundation over scalable lookup or comprehensive resource accounting.

RAM data has no persistence and is lost on drop or restart. A future ext4 backend
can implement the same trait over a device-layer block interface, with block
geometry, bounded transfers, error reporting and flush support defined alongside
real devices. Device construction, format validation, inode caching and any
recovery belong to that backend. App callers retain the filesystem interface.
Success does not currently guarantee durability: persistence/flush semantics
require a separate explicit contract when a persistent backend is added. No ext4
implementation or correctness claim is included here. Permissions, mount
namespaces, watchers and journaling are outside this change.

Focused red-first tests cover actual CRUD, offset/EOF/sparse behavior, truncation
and bounds, hierarchy/errors, and backend substitution. Four tests and library
builds for both freestanding targets passed in an isolated spark-2 workspace;
see the crate README for commands and evidence location. There was no runtime or
QEMU integration. Parent work owns workspace registration, lockfile, architecture
layer/unsafe budgets and eventual boot integration.
