# Native libc backing cache candidate

Only allocator policy map/unmap is changed. Ladybird and frg allocation algorithms
remain byte-identical to the parent; malloc/calloc/realloc/alignment contracts are
unchanged. Exact dead mappings can be retained in a256slot,64MiB cache with raw
ownership preserved. Raw eviction/reclaim occurs outside the metadata lock;
pending disposal remains charged. Existing context validation runs even on hits.
See toolchains/cxx/libc-large-cache/ for source, pins and host correctness tests.

Native baseline run.K0IhNuAk/oslargebase01 passes BEGIN +18samples +PASS, including
actual native allocation APIs and cross-thread frees. It is unpinned, so timing
is not a controlled same-core comparison. It was stopped after smoke acceptance;
no browser interaction acceptance is claimed for that run.

Candidate run.VKaVgn8o/oslargesmoke01 pinned CPU5 before guest execution passes
BEGIN +18samples +PASS, actual ordinary/aligned reuse,64MiB budget, explicit
empty reclaim, calloc zero, grow/shrink realloc content and cross-thread free.
Most warmed256-pair batches take38–40us (~150ns/pair), but several batches take
2.7–5.3ms. All outliers are retained, not removed. Baseline pairs take43–64us at
64KiB,56–67us at256KiB and151–163us at1MiB. Different CPU placement and guest
interruptions preclude attributing an exact speedup ratio to these samples.

This is a private allocator lease cache, not a replacement anonymous mapping
service. Application mmap still receives its original zeroing/ownership behavior.
It does not add independent images, revocation, process loading or SMP. Future
whole-image teardown must quiesce allocator clients and reclaim before revocation.
Candidate real Google HTTPS/search/scroll passed with actual QMP input and rendered
output retained in evidence/native01/. Full run.r9O1In3a completes26.44, all480steps with same30known Inferno errors;
final render inspected. It includes the OS compositor row/span change as well as
this cache; no isolated cache score gain is claimed. Host-only PMU counting ran
for20s with all events100% scheduled; no guest hooks or sampled interrupts.
Linux30.49 target remains unmet. Source-policy check passes.
