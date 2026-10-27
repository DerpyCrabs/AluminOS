# ADR 0068: Finite browser libc filesystem and capability surface

Status: implemented and Spark-verified; final browser link/activation belongs to
parent. This does not claim LibJS/Web execution, VM, native thread construction,
or unavailable POSIX services. The separately audited earlier AK/URL guest result
is evidence for the initial runtime, not browser execution evidence for this ADR.

## Scope and boundary

The actual browser native-memory closure retains 88 `aluminos_libc_v1_*` imports,
plus `aluminos_libc_executable_path` and nine browser bindings. Extend the existing
personality/typed backend rather than creating a kernel POSIX dispatch. The export
macro now defines 81 v1 functions plus executable_path: all retained non-VM/thread/
Exit imports and the additionally requested Faccessat. Eight retained symbols stay
unresolved: AllocateTcb, PrepareStack, Clone, GetCurrentStackInfo, Exit, VmMap,
VmProtect and VmUnmap. TcbSet, absent from this measured closure, is also not defined.
Other owners supply real VM/thread work. No placeholder for those services exists.

The native API gains `DirectoryEntry<'a> { object, kind, name }`, immutable owned
`DirectorySnapshot`, associated `Directory`, `snapshot_directory(&OwnedFile)` and
`relative_open(&OwnedFile, path, OpenOptions)`. Ordinary handles remain owned native
capabilities; all descriptor numbers, C modes, errno, dirent bytes and cursors stay
inside personality/libc/runtime. The backend's real Host/Frames/Scheduler hooks,
ResourceFile input and install_resources API remain unchanged. The backend source after resource import (not the browser undefined-symbol list)
was SHA256 10507b22d720f40d466bb66ea8ba1756dd06d0c5bf1be3c2424f117375e0790f.

## Actual filesystem behavior

OpenDir owns a directory snapshot; ReadEntries serializes actual snapshot object
IDs, names and kinds into the pinned x86 mlibc variable dirent layout. Snapshot
storage owns copied names and survives store changes/destruction in the pure test.
Native dot/parent entries use actual directory identities. The personality shares
an enumeration cursor with duplicates, encodes the next ordinal in d_off, aligns
records to eight bytes, never splits records and stages batch validation before
writing outputs. A too-small first-record buffer returns EINVAL without writes;
end of snapshot reports zero bytes. Directory Seek supports Start/Current ordinal
cookies and rewind, without recreating the snapshot. Open(O_DIRECTORY)/fdopendir
can lazily obtain the same owned snapshot on first enumeration.

Openat resolves relative to the actual owned directory, not an integer native fd
or a reconstructed pathname dispatch. Absolute paths ignore dirfd. AT_FDCWD uses
the owned component cwd once configured or changed. Backend resolution walks each
component in the private no-symlink namespace, checking directory kind/search
permissions before `.`/`..`; file/.. cannot bypass ENOTDIR. Root .. stays root.
Repeated/trailing slashes and . are resolved only through existing searchable
directories. Import itself still requires canonical paths and remains atomic.

Pread returns actual partial/EOF counts without changing the shared file cursor.
Access/Faccessat query actual metadata grants for the one configured principal,
including existence, read/write/search checks, AT_EACCESS, AT_SYMLINK_NOFOLLOW and
AT_EMPTY_PATH. GetCwd returns the canonical owned directory path; Chdir replaces
that capability only after lookup/type/search/path-output validation succeeds.
Imported files and directories retain their immutable grants. No unlink, rename,
replacement or external mutable filesystem authority is added, so open object IDs
remain stable. Creation/truncation already authorized by Open is unchanged; import
never grants application mutation of resource files.

Dup and Fcntl implement DUPFD/DUPFD_CLOEXEC, GETFD/SETFD and GETFL/SETFL. Close-on-exec
is descriptor-local; access/append/cursor remain shared. Only access bits (ignored
on SETFL) and append are accepted for status changes. Nonblocking, async, locks,
ownership/signals and unknown commands do not manufacture support. Dup minima and
capacity are checked before publishing or displacing resources. The finite GETFL
view reports access and append, not incidental lookup-only open flags.

## Authentic configuration and capability reporting

Preserve existing Config literals. The parent calls once, before initialize:

```rust,ignore
runtime.configure_browser(BrowserConfig {
    executable_path: authentic_component_resource_path,
    hostname: authentic_node_name,
    clock_ticks_per_second: declared_platform_tick_units,
    physical_pages: actual_boot_physical_page_count,
})?;
```

This validates bounded retained strings and positive representable platform values,
opens the current directory capability and rejects repeats. No guessed executable
path/hostname/memory size is supplied when configuration is absent. Existing
Config.stat.principal supplies both real/effective uid/gid; this one-principal
component has no set-ID transition. The initial personality umask is explicitly
000, consistent with the previous no-mask Open behavior; Umask changes it for
future creates. Native create grants still independently restrict creation, and
unsupported group/other/special creation modes fail instead of granting access.

Sysconf reports the actual 4096 page allocator unit, configured descriptor-table
capacity, one CPU eligible for this affine component, and configured tick/physical
page values. It does not claim all machine CPUs, available-memory accounting or
thread/VM/POSIX conformance. Explicitly absent capability selectors return
EOPNOTSUPP; unknown libc constants return EINVAL so the pinned libc may supply its
own compile-time constants. InetConfigured reports both false for this **libc
socket service**, which is absent; the independently implemented native networking
service is not presented as Unix sockets. Sleep genuinely waits through the typed
scheduler compare/park timeout with no personality borrow/mask held, handles
spurious wakeups and reports remaining time on interruption.

## Explicit absent capabilities

The following 38 retained functions return positive EOPNOTSUPP, never success,
without reading pointer payloads or modifying outputs. Each performs normal
activation/context checks. This is a deliberate service-availability result,
not a claim that underlying native APIs cannot ever grow such capabilities:

- No libc sockets or socket event loop: Socket, Socketpair, Accept, Bind, Connect,
  Listen, MsgRecv, MsgSend, Recvfrom, Sendto, GetSockopt, SetSockopt, Shutdown,
  Sockname, Peername, Poll, Ppoll, Pipe.
- No namespace/grant mutation capability: Mkdir, Rmdir, Unlinkat, Rename, Link,
  Symlink, Readlink, Chmod, Fchmod, Fchownat, Utimensat, Ftruncate.
- No durable-storage flush service for volatile RAM: Fsync, Fdatasync.
- No native terminal/ioctl, resource accounting/rlimit modification, or live task
  renaming service: Tcgetattr, Ioctl, GetRlimit, SetRlimit, GetRusage, ThreadSetname.

The exact machine-readable list is runtime/unsupported-exports.txt. No unsupported
wrapper is used for VM, TLS/TCB construction, stack preparation, Clone or Exit.
Future implementations must replace these errors only with real capabilities.

## Verification and limits

No local builds/tests, VMs, guests, ARM target builds, agents or production main/
policy edits. Spark3 native host tests use a private model over the actual
production FileStore helpers, not a fake hardware backend. Four browser regressions
(dirent offset, Pread offset, directory capability routing, writable import) fail
assertions before 13 restored-source tests pass. Actual export calls cover partial
records/EOF/rewind/shared enumeration, read-only resources, Pread partial/EOF and
cursor preservation, cwd/relative access, credentials/platform/executable path,
fcntl ownership and all 38 error-only exports with unchanged sentinel outputs.
The existing runtime's 15 core/boundary tests and five red regressions also pass.

Spark2 compiles dirent layout/constant checks and C type checks generated from all
82 Rust declarations against the pinned mlibc x86 target headers. The check caught
and fixed MsgRecv constness; red evidence is retained. No host libc layout is used.
Spark3 instantiates all 82 exports with the actual production Backend/Host/Frames/
Scheduler in the existing isolated x86 object fixture and checks the defined
symbols. Its closure comparison retains exactly the eight pending imports above.
All builds cap jobs at eight and preserve panic=unwind. Commands, logs, pending
imports and source hashes are under tests/personality-backend/evidence and
personality/libc/runtime/evidence. No browser executable success is claimed here.
