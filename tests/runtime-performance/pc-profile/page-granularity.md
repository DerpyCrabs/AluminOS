# Page granularity investigation (2026-10-28)

No mapping implementation change follows from this analysis. The actual Linux
reference's after-result smaps has4KiB base/MMU pages, no anonymous/file/shmem
huge mappings, THPeligible0 throughout both WebContent processes. Linux6.8.0-147
uses THP=madvise. This observation cannot prove every transient mapping, but
provides no support for attributing Linux's score advantage to THP.

Official Linux documentation explains TLB coverage and graceful fallback:
https://docs.kernel.org/admin-guide/mm/transhuge.html
https://docs.kernel.org/mm/transhuge.html
The benefits are workload-dependent and are not a score prediction.

Native backing already owns one physically contiguous exact frame lease. Aligned
runtime mapping aligns VA but requests physical alignment1 (personality_backend.rs
allocate path). Dynamic descriptors remain4KiB. Bootstrap RAM uses2MiB immutable
blocks; canonical-leaf-runs only accelerates verification, not translation.

A bounded future ARM contiguous-PTE implementation could preferentially allocate
exact-count backing at16-page alignment with fallback, then hint only complete
16page groups inside a single owner and publication transaction. GC16KiB owners
must not be merged across ownership. Protect/unmap must break/invalidate whole
hinted groups, with independent verification of every descriptor and attributes.
Linux's corresponding handling is in arch/arm64/mm/contpte.c. This is substantial
mapping work, not an encoder-bit toggle. Dynamic2MiB blocks additionally require
mixed-level topology planning and changes to exact-owned mutation paths.

Static RX/RO interiors could reuse existing bootstrap block construction with
exact permissions and unrounded boundaries, but actual run.r9O1In3a image PA
0x227b23000 versus VA0xffffffff80000000 is incongruent modulo2MiB. Thus no2MiB
interior exists for that linear image. Loader placement would need an independently
pinned/provenance-preserving change before such mapping could help.

A20second guest-only hardware-counting window during run.r9O1In3a reports
74,512,363,631cycles;93,495,611,473instructions;10,833,582DTLBwalks;
2,317,102ITLBwalks;352,896,967L1Drefills;53,213,221,087backend-stallcycles.
Events ran100% together on CPU5. This is one arbitrary benchmark interval,
not exclusive causal attribution or comparable Linux counters. Backend stalls
include multiple causes. TLB counts do not establish walk latency or justify
predicted speedup. No sampled interrupts/guest hooks were introduced.

Later host-side inspection distinguishes guest page tables from QEMU backing.
The long-lived Linux VM's 8 GiB RAM mapping was almost entirely backed by host
THP, while the fresh native VM had about 961 MiB resident and 182 MiB of host
THP. Both mappings were THP-eligible with the same QEMU RAM policy. Raw host
smaps are retained in `../allocator/alternatives/native-large03`. Thus the guest
4 KiB observation above does **not** rule out different stage-two translation
costs. This is a comparison confound, not evidence that changing VM options is
an OS improvement or that it explains the whole gap.
