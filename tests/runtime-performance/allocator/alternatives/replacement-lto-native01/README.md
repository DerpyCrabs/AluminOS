# Six-unit libc/allocator LTO correctness smoke

osmilto01, run.ZWGHZ646, CPU5 pinned before guest startup. All468 samples,
API/debug checks and cross-thread-free checks pass. Google HTTPS consent page
renders; no search interaction was performed in this run. The180second harness
deadline and unverified Google status are retained honestly.

This opt-in candidate materializes libc allocator/stdlib/config plus mimalloc C,
initializer and privatebootstrap objects as one LTO ELF unit. All publicsymbol
names/types/visibility/binding are preserved; enginearchives unchanged.
Small exported allocation median is worse than the separateallocator object
candidate in this diagnostic (20.81 vs17.23ns/pair for sizes<=1024). This does
not establish application performance; a separate fullbrowser run is pending.
