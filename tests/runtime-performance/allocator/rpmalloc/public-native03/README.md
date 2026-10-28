# Public rpmalloc native correction

Candidate osrpmalloc03@d1d207b2dd3d6716e7dab7ebb6f0efdf093716fe8d10c478efa36c697b16af4a,
run.AaX6Gct3, Spark3 ARM/KVM CPU5, 1 vCPU / 8 GiB. All 74 engine/dependency
archives unchanged. Public malloc/calloc/realloc/free and inline libc consumers
use the same rpmalloc family; this is not the earlier private-API trial.

Guest public API checks PASS status=0: overflow/failure preservation, zero-size,
alignments through 512 MiB, contents on realloc, zeroed reuse, errno behavior,
creator-thread exit and another-thread free. The allocator reports 18 maps,
12 unmaps, 1342181376 current bytes and one destructor cleanup at that point.

Actual Google HTTPS consent, rejection, search for `aluminos`, results and
scrolling were exercised with 32 QMP input events. Initial, home, search and
scrolled images were inspected. Some Google telemetry/subresources report
network errors; do not infer complete Google functionality from search success.
Stopped explicitly before the existing 120-second deadline after verification.
Automated diagnostic status remains unverified; this manual acceptance is limited
to the observed allocator and navigation checks, not Speedometer performance.

The earlier public-failed01 remains separate. alignment-correction reproduces
its bad huge-allocation metadata mask and verifies the correction on Spark2.
