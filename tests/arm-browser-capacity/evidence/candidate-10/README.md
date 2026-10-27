# Candidate10 aligned native allocation integrated build and source-policy audit

One Spark3 browser-speedometer build-only `run.dHhIz2z8`, invocation
`run-1793102974635926324-743864`, passes max8 jobs with frozen inputs11/bridge
integration. No guest/server or production source edit by this task. Exact ELF,
source manifest, build log, actual prologs/calls and analyzer are retained here.

Major frames remain main1503408, takeover1082624, setup3558496, enter7344,
change_owned1328432, inspect133376. New actual aligned paths are:

| Function | Frame bytes |
|---|---:|
| exported AnonAllocateAligned (boundary body inlined) |96|
| Ledger::allocate_aligned (backend aligned body inlined) |752|
| Backend::publish_view_layout |224|
| Backend::map_zeroed (ordinary alignment1 path) |272|
| Arena4096::reserve_aligned / remove |32 /16|
| native Host::map_owned |416|
| hardware Runtime::map_owned |336|
| owned_view_smoke::run |752|

Inspection nested bound remains176448, explicitly including the larger sequential
ManifestLookup constructor/sort branch (candidate8/9 basis and retained pinned
Rust sort-depth source). Reserve/remove branch48 is much smaller than the
metadata publication branch and is not summed with its sibling.

Bootstrap = main1503408 + smoke752 + runtime176 + change1328432 + inspect176448 =
3009216 bytes, leaving1185088 under4MiB. Takeover chain2762480 remains smaller.

Conservatively covering the ordinary alignment1 allocation through this API,
browser ledger/protection chain = export96 + ledger752 + map_zeroed272 +
publish224 + host128 + runtime176 + change1328432 + inspect176448 =1506528,
leaving590624 under2MiB remaining mapping guard. The explicit aligned path skips
map_zeroed and is smaller. Aligned map/publication =96+752+224+416+336+535008+
701104+176448=1414384, also smaller. Preflight/publication are sequential siblings.

Startup80+16+7344+3558496=3565936; plus conservative metadata totals5072464,
leaving3316144 under8MiB owner. Worker floor4MiB, bootstrap4MiB, owner8MiB and
remaining guard2MiB remain unchanged. These are finite changed-path bounds,
not arbitrary recursion/panic-path guarantees. Actual stack admission remains
necessary. Parent owns actual aligned guest smoke and workload acceptance.

## Exact frozen source-policy result: FAIL

`python3 <snapshot>/scripts/arch-check.py --root <snapshot>` was run once on the
same immutable build snapshot. Complete distinct failure is retained in
`arch-check-failure.log`; no automatic edits/recheck were performed. New aligned
boundary/exports/newtest budgets passed, but the whole source-policy check did
not. Observed failures include unregistered zero-unsafe test/evidence files,
removal.rs observed6 above ceiling4, and architecture-dispatch detections in
kernel main/owned_view_smoke/personality_backend. Parent was notified verbatim.
Build success and stack-fit evidence do not imply this policy check passed.
