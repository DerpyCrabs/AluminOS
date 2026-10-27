# Linux anonymous mapping measurements

Run with `python3 tests/mapping-performance/linux/run.py`. Compilation and benchmark execution happen only inside the existing Spark3 ARM Linux reference VM, one compiler job. `command.json`, `environment.txt`, `raw.csv` and `summary.json` retain command, environment, individual nanosecond samples and nearest-rank p95/median. Clang19.1.1, C17, O3; CLOCK_MONOTONIC_RAW. Each cell has three discarded warmups and21 measured trials, fixed counts rather than a throughput deadline. No VM tuning, cache dropping, service stopping or browser interaction.

Sizes:4096,65536,1048576,16777216bytes. Live counts1,64,512 mean one target plus0,63,511 existing materialized4KiB allocations. Background allocations survive all trials within a cell and are verified afterward. Linux may merge adjacent compatible VMAs: allocation count does not assert distinct VMA count. This bounds physical pressure while testing repeated operations with live allocation state.

The staged target anonymously reserves private RW memory, checks page alignment, verifies each page-start byte is initially zero and writes zero there through a volatile pointer to force private physical materialization. Reservation and materialization are separately timed. Untimed verification writes/reads a sentinel at each page start. RW→RO and RO→RW use mprotect, with a read after RO and verified writes after RW. Release times munmap. Independent end-to-end measurement reserves/materializes/releases without protection changes or printf between stages. The additional `allocate_full_zero_verify_release` variant writes and reads every byte, deliberately adding full-buffer bandwidth cost. The RO check verifies readable data, not a deliberate write fault. Timer and check overhead are included; no subtraction.

Compare eager AluminOS allocation to Linux reservation plus materialization, never to mmap alone. Native eager full-page zeroing corresponds to Linux fault-time private-page zeroing; the page-start write forces that Linux work. Full-buffer variant is reported separately. The preserved browser remains visible: environment records WebContentRSS around7.34GB and only~1.5GB available before measurement. These short trials are contextual microbenchmarks, not isolated kernel instruction timings, and have no repeatability claim across independent VM boots.

# Linux6.8 mapping/TLB reference

Retained upstream tagv6.8 files and SHA256/official repository URLs are in `sources.sha256`. Guest is Ubuntu6.8.0-147-generic, so these are architectural upstream reference code, not a claim of exact Ubuntu patch identity.

`mm/memory.c:do_anonymous_page` installs anonymous PTEs and calls `update_mmu_cache_range`; `arch/arm64/include/asm/pgtable.h:update_mmu_cache_range` deliberately performs no operation on this user-fault path, tolerating a repeated fault instead of adding a publication barrier to every fault. This supports avoiding indiscriminate whole-TLB invalidation on fresh absent→present mappings, but does not independently establish the publication protocol for EL1 kernel mappings.

`tlbflush.h:flush_tlb_page` uses an ASID-encoded VA and VALE1IS, bracketed by store/completion barriers; user-range invalidation similarly carries ASID and can use range operations or whole-mm fallback. Permission changes and retired translations require a correctness protocol, unlike merely adding a previously absent mapping. `pgtable.h:pte_modify` expresses protection-bit replacement. No blanket statement that RO→RW needs no flush is justified by the no-op fault hook.

For global kernel mappings, `flush_tlb_kernel_range` uses VAALE1IS (all-ASID VA invalidation), DSB ISHST before, DSB ISH plus ISB after; sufficiently large ranges fall back to `flush_tlb_all`. Intermediate table walk invalidation uses VAAE1IS. AluminOS's shared EL1 global mappings must use the corresponding global translation scope, not Linux userspace ASID assumptions. Batching publication/invalidation at a transaction boundary is a plausible general implementation direction, but these sources alone neither prove AluminOS correctness nor establish an optimal threshold.

## Separated allocation profile

The default runner now selects `mapping separated`: each background reserves8KiB, materializes its first4KiB and retains a PROT_NONE4KiB guard afterward. `metadata.txt` records actual /proc/self/maps line count after each background set and getrusage minor/major faults and maximum RSS. Guard setup and observation are outside timing. This prevents adjacent RW background regions coalescing. `packed-raw.csv` and `packed-summary.json` preserve the earlier full-buffer packed run. The exploratory first run before adding full-buffer measurement was overwritten before the retention request; its raw samples are not retained and should not be cited. The target itself remains the exact requested size; guards concern only background live-set state.

Recommended native comparison: identical four target sizes,0/63/5114KiB live background owners,3warmups and21fixed trials; staged and independent end-to-end variants. Retain native owner-count metadata and timer resolution. Do not attribute differences solely to translation maintenance: native eager physical contiguous allocation, zeroing and ownership verification differ from Linux anonymous page faults.

`materialized-smaps-probe.txt` is a separate untimed16MiB private anonymous
Python-mmap probe with the same page-start zero stores (`probe.py` is its
readable reproduction). It reports16MiB resident/private dirty,4KiB kernel/MMU
pages, zero AnonHugePages, THPeligible0 and zero swap. It is evidence for that
probe, not per-trial proof of every C allocation's page size. Memory PSI
avg10/60/300 were zero; totals are historical counters. `metadata.txt` reports
zero major faults throughout the separated benchmark.

Upstream source snapshots use a `.txt` suffix to distinguish research evidence
from compiled project code; their bytes and upstream-path hashes are unchanged.
