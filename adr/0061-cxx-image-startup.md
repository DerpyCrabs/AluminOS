# ADR0061: bounded original-ELF capture and native IFUNC startup

Status: implementation preparation; parent integration and guest acceptance pending.

The final native x86 image contains real upstream mlibc TLS and an IRELATIVE
`strcmp` resolver. Neither an invented TLS offset nor replacement `strcmp` is
acceptable. Limine EXECUTABLE_AND_MODULES bytes outside the linked image are
omitted by the current boot manifest, so the original ELF cannot be borrowed
across mapping takeover.

## Source and API contract

`arch/x86_64/cxx_image.rs` imports `crate::boot_memory::Image` and its sibling
`super::personality_tls::TlsMetadata`. The parent declares both architecture
modules and performs this sequence:

1. Obtain authentic original file bytes through the pinned Limine 0.6.5
   `ExecutableFileRequest::new()` request, then
   `request.response()?.executable_file().data()`. The parent authenticates
   that this is the exact executing ELF and keeps the bootloader mapping live
   until capture finishes. No synthetic RAM or numeric capability is accepted
   as proof of that fact.
2. Form `Symbols` from actual linker addresses, each passed through
   `core::hint::black_box` *before* comparison (distinct extern symbols can
   alias at empty array boundaries). `sections` is `[__image_start,
   __text_start, __rodata_start, __data_start, __image_end]`; these must also
   equal the script's adjacent section ends. `tls` is `[__tls_start,
   __tls_file_end, __tls_end, __tls_alignment]`; the absolute alignment symbol
   is an address/value, never a memory load. `rela` is `[__rela_start,
   __rela_end]`. `callbacks` is `[[__preinit_array_start,__preinit_array_end],
   [__init_array_start,__init_array_end],[__fini_array_start,__fini_array_end]]`.
3. Call safe `prepare(file: &[u8], image: Image, symbols: Symbols) ->
   Result<Prepared, Error>` after forming the authentic Image and before
   takeover. This performs only bounded numeric parsing and copies. Safe
   construction does **not** authenticate ownership or code. `Prepared` has no
   file lifetime: it owns a 16 KiB TLS template buffer, 64 relocation records,
   and three arrays of at most 256 callback addresses. Its inline storage is
   about 24 KiB; parent must provide adequate boot stack, including compiler
   temporaries. No heap allocation occurs. Oversize inputs fail closed.
4. Keep Prepared through takeover. The parent may Box/leak it only after heap
   setup and under its authentic Host interrupt mask. It need not retain or
   map the original ELF. `prepared.tls` is genuine `TlsMetadata`;
   `prepared.initialized()` returns exactly p_filesz original bytes, including
   initialized padding. A zero-size template still retains the real p_offset.
5. Complete FP/extended-state and unwind setup before
   `unsafe { prepared.resolve_once() }`, under the sole-CPU Host mask. No C++
   invocation, including TLS helpers/constructors, may precede this resolution.
   On any error halt startup; an attempted resolver call permanently consumes
   the global latch, even if its return is invalid. All metadata preflight is
   before latch/calls; a preflight error itself performs no calls or writes.
6. `unsafe { prepared.preinit()/init()/fini() }` returns
   `Result<&[Callback], Error>`, where `Callback = unsafe extern "C" fn()`.
   Preparation freezes original ELF callback address bits and requires each
   pointer in RX. Each accessor compares the retained loaded table to those
   frozen bits before forming a function-pointer slice. Empty arrays return
   `&[]` without dereference. Retain the authenticated RO image for the slice
   lifetime. Accessors neither execute callbacks nor establish runtime order;
   parent passes them to its real initialize/fini lifecycle after prerequisites.

## Admission and safety boundary

Only ELF64 little-endian x86-64 ET_EXEC version 1 is admitted. Header sizes and
bounded program/section tables are checked; extended counts, dynamic/interpreter
headers, load bias and additional segment arrangements fail closed. Exactly
four contiguous LOAD ranges must match the actual linker boundaries and expected
RW/RX/RO/RW flags, plus exactly one PT_TLS. TLS VA, filesz, memsz, alignment and
LOAD file translation must match linker symbols; original file extents are
checked even for empty TLS. Current observed TLS is filesz=0, memsz=572,
align=8, but implementation does not hardcode these values.

The exact allocated SHT_RELA section must match the linker range and its RO
LOAD file translation. Other allocated REL/RELA/RELR sections fail closed.
All records must have type 37 and symbol 0, unique aligned eight-byte targets
in the data RW interval, and resolver addresses in RX. Before calls the actual
retained linker table is compared against the frozen records and all records
are preflighted again. Every returned address must be RX. All results are
collected before any relocation-slot writes; cache effects cannot be rolled
back. There is no symbol lookup or general dynamic-loader interface.

Address checks cannot establish executable ABI, resolver safety, ownership or
quiescence. The unsafe caller attests exact upstream resolver code, retained
image leases/mappings, exclusive mutable slots/cache without live Rust aliases,
masked IRQs and no concurrent CPUs/users. Resolvers must not allocate, use TLS,
stack protectors, unresolved IFUNCs or unwind; they have the no-argument C ABI
returning a function address. The supplied final ELF's genuine
`__mlibc_resolve_strcmp` was disassembled: CPUID/XGETBV feature dispatch with
writes to its image cache, no allocator/TLS/protected frame or calls. This audit
must be renewed if linked resolver code changes. No resolver is substituted.

## Unsafe budget and evidence

Parent must add exact budget entries (this subtask does not edit budget files):

- `arch/x86_64/cxx_image.rs = 15`: callback type (1), callback accessor contracts
  and forwarding blocks (6), shared callback implementation contract and two
  raw-slice blocks (3), resolver contract/raw table/call block/function type/
  slot-write block (5).
- `tests/cxx-image/src/lib.rs = 0`.

The temporary remote-only compile fixture has four unsafe keywords (two export
attributes, function contract and forwarding block); it is not installed in
kernel main. Real x86 object compilation includes the production boot-memory,
frame owner and TLS modules, without synthetic ownership or resolver execution.
Tests run on Spark 2 with eight jobs; pure numeric tests run on its host, while
the kernel fixture compiles for x86_64-unknown-none. No ARM kernel build, local
build/test, VM run or guest acceptance is claimed. Evidence under
`tests/cxx-image/evidence` includes the initial missing-module red, behavioral
negative controls, actual ELF hash and disassembly, source hashes, passing
parser tests, x86 compilation and object machine/symbol records.

## Pre-guest lifecycle layout correction (2026-10-27)

The actual `run-1793049937020291108-3605769` Cxx ELF failed the layout
checker before guest launch: merging writable input INIT_ARRAY/FINI_ARRAY
sections made all of `.rodata` carry SHF_WRITE despite its read-only LOAD.
Both installed LLD 18 and pinned Rust LLD 23 lack GNU `(READONLY)` support
(the pinned linker probe is retained). The x86 script now emits separate
`.preinit_array`, `.init_array`, and `.fini_array` output sections with
8-byte alignment, still in the same immutable RO/NX LOAD and inside
`__rodata_start..__rodata_end`. Callback symbols and priority ordering are
unchanged; no runtime write or permission expansion is introduced.

The layout checker permits inherited SHF_WRITE only for these exact lifecycle
names, with their matching ELF array types, exact linker symbol bounds,
8-byte entries/addresses, restricted flags, and containment in the explicit
immutable image range. Empty symbol-only LLD sections may be PROGBITS.
Ordinary `.rodata`, arbitrary orphans and executable sections retain their
existing permission checks. Duplicate/missing nonempty lifecycle sections
fail closed.

Spark2 isolated evidence is at
`/home/crab/Projects/AluminOS-runs/cxx-layout.T83xgYFj`; copied logs and source
hash deltas are under `tests/cxx-layout/evidence`. The regression first failed
with the original script/checker, then passed under LLD 18 and pinned LLD 23,
including initialized TLS, TBSS-only, empty lifecycle/TLS and negative controls
for writable rodata/orphan, executable callback, wrong type and wrong bounds.
The actual x86 Cxx kernel was rebuilt with eight jobs from the failed run's
frozen source plus only the linker/checker/fixture changes, using byte-identical
copied archive inputs. It passed the actual layout checker; its ELF SHA-256 is
`862a7a46e2ec1689a8eccfef9d82c1cba5d99228fe96083a199f703e2f715ee8`.
The frozen source manifest SHA-256 is
`17a0dada029c2743b1088fb57469757e30d5620749a73dde279f634b2012f2fa`.
Original failure artifacts are preserved. No local test/build, ARM target,
VM, QEMU, child agent or guest execution was used; guest acceptance remains
with the parent integration task.

## Actual browser libc++ override range (2026-10-27)

The strict 76-archive browser link exposed missing `__start___lcxx_override`
and `__stop___lcxx_override`. Pinned LLVM 19.1.1 libc++'s
`overridable_function.h` uses these bounds to detect replacement of the base
allocation functions. The genuine libc++abi `stdlib_new_delete.cpp.o` places
four functions in its 234-byte AX `__lcxx_override` section. Our `.text` merge
needs explicit bounds around `KEEP(*(__lcxx_override))`; these describe retained
real code and its alignment padding in RX, rather than invented empty symbols.
No global GC/undefined-symbol flag or lifecycle validation rule changes.

`tests/browser-link-layout` records a missing-bounds red, a no-KEEP retention
negative control, passing LLD 18/pinned Rust LLD 23 fixtures, and the actual
x86 release browser link/layout proof. Spark2 isolated directory is
`/tmp/aluminos-browser-link-layout.zyDEHoJh`, with fresh private Cargo output.
The final source adds only the linker fix and the parent's three approved
stack-observation files to the original wiring source; original source and
both link/readonly-output failure logs remain unchanged. Full input hashes,
source delta and build command are retained. Final ELF SHA-256 is
`ffe1c2832f608dc41124deb8bb7749e774406eb3b3b845d521b5b5db563b6db6`;
source manifest SHA-256 is
`69a9f2bb8919232e81ebdaedfcc785f9a98fe2c98c5d5bfdaabca163f0ba6689`.
All four genuine functions are contained in RX bounds
`[0xffffffff82f7ccf4, 0xffffffff82f7cdea)`; no strong undefined symbols remain.
The optional weak hooks `ak_assertion_handler`, `frg_log`, and `frg_panic`
remain undefined. The existing layout checker passes unchanged. Spark-only,
x86-only, at most eight build jobs; no guest execution or runtime acceptance.

### Full-browser constructor capacity (2026-10-27)

The first actual linked-browser guest rejected `Callbacks` before activation.
The retained ELF `ffe1c2832f608dc41124deb8bb7749e774406eb3b3b845d521b5b5db563b6db6`
has 2,024 init-array entries (`0x3f40` bytes), beyond the small-entry limit of
256. The finite bound is now 2,048; RO bounds, alignment, per-entry RX checks and
loaded-array equality remain unchanged. This adds 43,008 bytes to the three
inline callback arrays. The parser test uses the actual browser ELF and symbols,
reproduces rejection before the change, and retains oversized-array rejection.
It is explicitly ignored in the small-Cxx test suite and selected with
`actual_browser_callback_capacity -- --ignored` and `CXX_IMAGE_SYMBOLS`.

Evidence: `tests/browser-build/evidence/first-guest/`. Initial guest exit 35 is
preserved. A copied Cargo output cache retained absolute generated architecture
paths and yielded the old ELF; that build is not correction evidence. The
corrected image uses a fresh Cargo output directory. Guest execution of the
larger constructor set remains a separate acceptance gate.
