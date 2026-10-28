# Mimalloc v3 host screening — not adopted

Spark1 `/home/crab/Projects/AluminOS-mimalloc-v3-probe01`, CPU5, serial
pinned Clang19.1.1 builds, -O2 -march=armv8-a -mno-outline-atomics,
release/debug0/security0, no LTO. This is native Linux on Spark1, not the
Linux comparison VM or AluminOS. No production artifact changed.

Upstream v3.6.0 commit b18ab4eef383f655e760881b02eff8af02800879,
archive SHA256 05b45988f07a940831ad156f10b0aeb84805b1f030004488939efe08f718b4c7.
Source: https://github.com/microsoft/mimalloc/tree/b18ab4eef383f655e760881b02eff8af02800879
The existing v2.5.2 source is commit2406cc5f3ab6d6e54fe560cdd66fa46eee775312.
Exact compiler/binary hashes and commands are retained. The C++ harness uses
private mi_malloc/mi_free; its own std containers still use host glibc.

The closest existing allocator alternatives matrix is reused, removing its
2GiB RLIMIT_AS. Four live payload sizes (1/16/128/512MiB), random replacement
or distinct burst64, full payload cache-line touches inside/outside timing,
three samples each. Version order alternates by cell. All32 processes/96 samples
completed, including content, uniqueness and cross-thread free checks. There is
no implied general thread-lifecycle or native integration acceptance.

IMPORTANT: legacy CSV backend label mimalloc_2_5_2 is identical for both binaries.
The JSON header immediately preceding each process identifies version v2/v3;
commands.json and hashes.json identify its executable. Do not infer version from
that CSV column. medians.json records ns/pair from ns/pairs, not total ns.

V3 regresses most medium/large cells at the current platform codegen settings.
This does not establish a universal allocator ranking: upstream's default ARM
configuration enables armv8.1-a, and v3 enables detailed statistics by default.
The statistics confound is tested separately in ../mimalloc-v3-controls/.
Do not port v3 based solely on its release recommendation. No Ladybird source,
archive, benchmark or production OS code was changed by this experiment.
