# Candidate12 finite child TLS/TCB quarantine and allocation-stage diagnostics

Real run.7nbr7Tub failed at185/480 steps with generic native-threads fatal,
without mapping capacity exhaustion. Last sampled2347 live allocations/138559
pages/480 tables. Exact serial hash/tail retained in `previous-failure.txt`.
Source investigation shows every successful allocate_tcb occupies a child record;
reap retires its scheduler handle and unregisters runtime/service identities but
retains TLS/TCB ownership. Only whole-component reclaim_quiescent removes records.
Thus64 was a lifetime child bound, consistent with~62 prior iframe loads. The
old log lacks exact counts: this candidate does not claim that cause verified.

Only production file changed is kernel/src/personality_threads.rs. The ARM-only
Google profile selects256 lifetime records (160 suite loads plus finite headroom);
default64 remains unchanged. No TASK_LIMIT/live runtime TCB registry increase,
TLS recycling, off-stack reap change or pointer ownership relaxation was added.
256 is finite diagnostic capacity, not general reclamation or proof every run fits.

Allocation diagnostics snapshot used/live-handle/prepared/quarantined counts
under a short immutable records borrow, then release it before calling existing
browser_guest::native_failure. That output path does not query Host/context or
scheduler state. It logs new-tcb successes at powers of2, including64, and65
crossing; failures retain named admission/registry/record-capacity/scheduler/tid/
stack-admission/stack-size/stack-frames/stack-map/entropy/initial-thread/TLS/
publication stages and original error mappings. Quarantined means record with
no prepared ID and no live handle; prepared and live are separately counted.
Initial owner is not a child record. No new unsafe construct was introduced.

## One build/policy check and actual frames

Single Spark3 browser-speedometer build-only `run.zZm5zjwC`, invocation
`run-1793106208673733346-1340463`, passes max8 jobs. Same frozen source-policy
check passes once. No guest or other build by this task. Exact source/ELF,
complete build, policy result, analyzer and prologs/direct calls are retained.

| Actual changed-path frame | Bytes |
|---|---:|
| exported AllocateTcb (backend body inlined) |848|
| exported PrepareStack |928|
| exported Clone |832|
| Backend::stack |336|
| Backend::tcb_diagnostic |256|
| OwnedStack drop |224|
| browser_guest::setup |3558496|
| browser_guest::enter |7344|

The larger registry construction reuses existing setup-frame space; actual setup
remains3558496. Major main1724592/takeover1082624/change1328432/inspect133376 are
unchanged. Prior bootstrap bound3230352 fits4MiB; startup+metadata5072464 fits
8MiB owner. Worker floor remains4MiB and remaining mapping guard2MiB.

Conservative PrepareStack+stack+map/publication =928+336+1413312=1414576.
Replacement drop path =928+224+host160+runtime176+change1328432+inspection176448
=1506368, below the existing conservative1506528 metadata bound (590624 margin
under2MiB). Diagnostics256 and small output helpers are much smaller than the
metadata branch. These are finite changed-path bounds, not arbitrary recursion
or panic-path guarantees. Guards/current-stack admission remain required.

Parent owns actual guest confirmation of success at64/65 and identification of
any other failure stage. Build/policy/frame passes alone do not establish that
the old generic fatal was specifically record-capacity exhaustion.
