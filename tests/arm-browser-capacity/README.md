# Google-only manifest capacity candidate

The parent diagnosed real manifest exhaustion: request76 pages,295 live owned
mappings,36766 live pages (~143.6MiB),511 lifetime mapping attempts. Freed
mappings were genuinely retired. Existing248-page publication chunks can create
multiple manifest intentions per owned allocation; the failure was exact
`Manifest(Capacity)`, not a failed alias/security check.

Only `kernel/src/boot_memory.rs` changes policy: the explicit
`test-browser-google` feature selects1024 intentions; other supported images,
including existing x86 browser, remain512. No table-page/descriptor-write bound,
ownership authority, alias rule, planner semantics, stack size or thread
admission limit changed. No2048 candidate or merged/subrange protocol was added.

The requested build-only command passed on Spark3, max8 jobs:

```
scripts/remote.sh build --target aarch64 --case browser-google
```

Checkout: `/home/crab/Projects/AluminOS-runs/run.puIQzmhS`.
Build invocation: `run-1793091429994157547-2795781`.
The exact final ELF and checksum are recorded in `evidence/elf.sha256`.
**No guest was run by this task.** Parent owns subsequent working-set/guest
verification; capacity1024 is a finite diagnostic allowance, not proof the
whole Google workload fits.

## Actual compiled stack evidence

`audit.py` runs nm/objdump only on the remote final ELF and retains selected
fixed-stack prologs and direct callees in `evidence/frames.json`. It accounts
for AArch64 page-probe loops once, plus the trailing allocation and register
save. The relevant observed frames are:

| Function | Bytes |
|---|---:|
| kernel_main |346192|
| takeover_inner |241632|
| prepare_with_shared_firmware |88304|
| boot_manifest |82080|
| owned extend_mapping_inner |141744|
| owned preflight_extension |129984|
| owned publish_extension |194160|
| change_owned |382144|
| inspect_tree |17072|
| Walker::walk |112–128 per level, max4 levels|

Preflight and publication are consecutive alternate callees of extension, so
their frames are not summed together. The largest affected bootstrap chain is
kernel_main + owned_view_smoke464 + Runtime::protect_owned176 + change_owned +
inspect_tree +4×128 walker =746560 bytes (~729KiB). This leaves302016 bytes
(~295KiB) below the existing1MiB bootstrap stack. Startup table takeover and
boot-manifest generation have lower corresponding sums.

The affected browser metadata chain includes the native128-byte host boundary,
176-byte runtime boundary, change_owned, inspection and bounded walker:
400032 bytes (~391KiB). It fits the admitted768KiB stack with386400 bytes
(~377KiB) remaining, and the4MiB browser owner stack with larger headroom.
Small leaf helpers/publication bookkeeping are below the retained margin;
change_owned's BBM closure is10304 bytes, smaller than its inspection callee.
This is an audit of the changed bounded metadata paths, not a universal bound
on arbitrary C++ recursion or every future caller's already-consumed stack.
Existing stack probes and guard/admission checks remain required.

## Why this bounded candidate

Mapping and Option<Mapping> are40 bytes. On pinned ARM Rust, Manifest storage is
20488/40968/81928 bytes for512/1024/2048 entries. A prepared extension embeds old
and prospective manifests, so temporary frame cost grows faster than one array.
The actual1024 output was audited rather than extrapolating from one512 frame.

Coalescing adjacent intentions could reduce pressure but requires a genuine
owned subrange-change protocol: exact translation/permission coverage checks,
untouched left/right reconstruction, alias revalidation, fail-before-write
rollback, and split/capacity/retirement tests. Merely merging insertion or
replacing exact equality with covers would violate current exact-change
semantics. That larger security-sensitive change is unnecessary for this
measured bounded candidate and remains outside this task.

## Candidate2: Google1GiB /1024 table pages

After the manifest gate was passed, the real512MiB guest exhausted genuine
Frames. The parent separately selected Google-only1GiB memory and its exactv4
launch contract. `kernel/src/boot_store.rs` now selects1024 table pages only by
`test-browser-google`; other supported images retain512. Architecture dispatch
remains in the board/harness, with no target_arch gate in generic kernel code.
No guest was run by this task and no other storage/stack bounds were changed.

The final integrated build-only candidate passes on Spark3:
`run.zbxC0E4O`, invocation `run-1793092115329471717-2930233`.
Its independent evidence is under `evidence/candidate-2/`; the preceding
manifest-only candidate evidence remains intact.

Observed actual P1024/N1024 frame sizes are:

| Function | Bytes |
|---|---:|
| kernel_main |346192|
| takeover_inner |274416|
| owned extend_mapping_inner |149936|
| owned preflight_extension |146880|
| owned publish_extension |203376|
| change_owned |409840|
| inspect_tree |33968|
| Walker::walk |112–128, max4 levels|

The affected bootstrap maximum is791152 bytes (~773KiB), leaving257424 bytes
(~251KiB) below1MiB. The affected browser mapping/protection metadata chain is
444624 bytes (~434KiB), leaving341808 bytes (~334KiB) below the admitted768KiB
thread stack, and more under the4MiB owner stack. Preflight/publication are
consecutive phases and not summed together; publication nested with extension
and inspection is below the change_owned chain. These are bounded metadata
path measurements, not proof against arbitrary C++ recursion or future callers
consuming that entire remaining margin.

Two preceding attempts are preserved for provenance. The first snapshot had a
now-rejected generic target_arch gate, corrected to feature-only. The next
snapshot included the newv4 contract before boot_launch recognizedv4: constant
rejection caused LLVM to remove all mapping/runtime code, leaving kernel_main
with only96 bytes. That ELF is under `candidate-2/rejected-v4/` and is explicitly
**invalid stack evidence**. A final fresh build after marker/boot_launch fixes
retained the actual full runtime; only this integrated build supplies the frame
figures above. Parent was notified before any guest retry.

## Candidate3: Google1024 frame partition extents

The real1GiB Google guest reached the consent screen, then a128-page allocation
failed with `Allocation(Capacity)` and availability
`(512 extents,124655 free pages,106174 largest-free-extent pages)`. That is
~486.9MiB still free, with a~414.7MiB contiguous extent for a512KiB request:
metadata capacity, not physical backing shortage. The exact retained failure
excerpt and original serial SHA256 are under `evidence/candidate-3/`.

Only `kernel/src/frame_owner.rs` changes policy for this candidate:
`test-browser-google` selects EXTENT_LIMIT1024, other supported images retain512.
The parent's availability() method is preserved. VM size, mappings, table arena,
frame lease ownership, free/coalescing semantics and all stack bounds are
unchanged. Both free and leased partition extents count toward this finite limit.

One build-only candidate passes on Spark3, max8 jobs:
`run.JPpXGHUG`, invocation `run-1793092398445531780-2985372`.
No guest was run by this task. Candidate3 evidence separately retains the exact
ELF/source identities, full build output and stack prologs/direct calls.

The actual kernel_main frame is360416 bytes (+14224 over candidate2).
FrameOwner::acquire is24768 bytes with NumericFramePool construction inlined;
its main+acquire construction chain is385184 bytes, below the mapping path.
Frames::allocate is128 bytes. All previously audited table/planner frames remain
unchanged. The affected bootstrap maximum therefore becomes805376 bytes
(~786.5KiB), leaving243200 bytes (~237.5KiB) under1MiB. The browser metadata chain
remains444624 bytes (~434KiB), below the admitted768KiB thread and4MiB owner
stacks. This finite metadata-path audit retains the same recursion/caller-stack
limits explained for candidate2. Parent was notified of these results before
any guest retry; further extent increases require new demand and stack evidence.

## Candidate4: Google2048 intentions/extents,2MiB bootstrap

The real TLS-fixed Google/observer guest `run.ZNUjlWEF` consumed the1024
manifest bound at806 live owned mappings/96821 pages, requesting512 pages;
1271 lifetime maps and~21s mapping time were observed. Exact failure excerpt
and serial hash are retained separately under `evidence/candidate-4/`.

This candidate changes only the requested Google feature constants:
MAP_CAPACITY2048, EXTENT_LIMIT2048, and Limine StackSizeRequest2MiB. Other
supported images retain512/512/1MiB. TABLE_PAGES remains1024 for Google, RAM
remains1GiB. No guard, child-stack minimum, timeout, alias or planner semantic
was changed. One build-only candidate passes on Spark3: `run.SeHekMEl`,
invocation `run-1793093752978634408-3229838`. No guest was run by this task.

Actual compiled frames:

| Function | Bytes |
|---|---:|
| kernel_main |614368|
| FrameOwner::acquire |49344|
| takeover_inner |479216|
| owned extend_mapping_inner |272816|
| owned preflight_extension |228800|
| owned publish_extension |367216|
| change_owned |737520|
| inspect_tree |33968|
| Walker::walk |112–128, max4 levels|

The affected bootstrap chain is1387008 bytes (~1.323MiB), fitting the requested
2MiB with710144 bytes (~693.5KiB) remaining. It would exceed the old1MiB
bootstrap stack. The affected browser metadata chain is772304 bytes (~754.2KiB),
including128-byte host and176-byte runtime boundaries plus bounded inspection.
The current remaining-stack admission guard is786432 bytes (768KiB), leaving
only14128 bytes (~13.8KiB) above that measured chain. Page-rounded measured
minimum is774144 bytes (756KiB), before any unaccounted shim/leaf stack.

That is a narrow margin, not a proof for arbitrary future callers/C++ depth.
The current1MiB child minimum permits at most256KiB already consumed when the
768KiB guard admits mapping. The4MiB initial owner has more room. No worker or
guard increase was silently applied. Parent should explicitly decide whether
to retain this narrowly measured allowance or choose a more conservative
remaining allowance (for example1MiB) with a2MiB usable worker minimum; those
numbers are a proposed policy with headroom, not a measured necessity.

Relevant parent decision callsites:

* `kernel/src/browser_guest.rs`: current_stack_admitted requires stack.size>=1MiB
  and current remaining>=768KiB; initial owner allocates1024 pages (4MiB).
* `personality/libc/thread-runtime/src/mapping.rs`: MIN_STACK1MiB and
  MAPPING_ALLOWANCE768KiB; admits_stack is shared thread mapping admission.
* `kernel/src/personality_threads.rs`: reserve_tcb initially allocates1MiB;
  prepare_stack replaces it when request.bytes differs, using genuine owned
  guarded mappings and rebinding the unstarted TCB stack report.
* `personality/libc/thread-runtime/src/lib.rs`: StackRequest::new maps an
  unspecified zero-byte request to1MiB and rejects requests below MIN_STACK.

Changing only the initial child reservation would not enforce a larger final
minimum: prepare_stack can replace it according to StackRequest. Any parent
policy change must coordinate these admission/default/final-allocation sites
and preserve fail-closed checks. Full frame/source/ELF evidence remains in the
candidate4 directory; prior candidate3 evidence is unchanged.

## Candidate5: explicitv5/2GiB launch and2048 table pages

The real `run.U6eSpvMr` physically typed a search URL, received HTTP200 and
observed Google Search/search?q=aluminos DOM state before genuine frame
allocation failed: request128 pages, availability1629 extents/2688 free pages/
126-page largest free extent. Only10.5MiB remained free, and the largest
contiguous range was504KiB for a512KiB request. This demonstrates physical
working-set exhaustion, not extent metadata exhaustion. Exact failure excerpt
and serial hash are retained in `evidence/candidate-5/`.

The explicit Google profile now authenticatesv5 with memory2048MiB and
TABLE_PAGES2048. The contract differs from the reviewed networkv3 bytes only in
its version/memory lines; all pinned QEMU/slirp/firmware/device/input proof lines
remain identical. Xtask produces exactly `-m 2048M`, validates it against that
profile, and supplies `aluminos-launch-v5`. Boot capture recognizes exactv5
bytes/unique marker and its HTTPS/input handoff, while preservingv2/v3/v4
recognition. Future Speedometer runs inherit this profile by their established
Google feature relationship; the already-running Speedometer snapshot was not
modified. Ordinary/x86 profiles remain unchanged.

MAP_CAPACITY2048, EXTENT_LIMIT2048, bootstrap2MiB, current Google worker2MiB
usable floor/1MiB remaining guard and4MiB browser owner remain unchanged. The
worker policy was explicitly selected by the parent after candidate4; its
backend reports the genuine floored allocation to libc. No timeout or guard was
weakened by this candidate.

Build-only Spark3 `run.BWIARLT1`, invocation
`run-1793095260805622877-3515677`, passes with the actual full runtime present.
No guest was run by this task. Actual compiled affected frames are:

| Function | Bytes |
|---|---:|
| kernel_main |614368|
| takeover_inner |544752|
| owned extend_mapping_inner |289200|
| owned preflight_extension |262608|
| owned publish_extension |385648|
| change_owned |738528|
| inspect_tree |67760|
| Walker::walk |128, max4 levels|

The affected bootstrap chain is1421808 bytes (~1.356MiB), below2MiB with675344
bytes (~659.5KiB) remaining. Browser metadata is807104 bytes (~788.2KiB), above
the superseded768KiB allowance but below the **current**1MiB remaining guard
with241472 bytes (~235.8KiB) margin. The2MiB worker floor and4MiB initial owner
are unchanged. As before, this audits finite metadata paths, not arbitrary
future caller recursion. No additional worker-stack change is required by
these measured paths under the parent's current guard policy.

Focused Spark1 pinned-toolchain verification passes11 exact launch tests and
one marker-selection test: v5/memory identity, unchanged existing profiles,
fixed firmware/device contract lines, rejected memory/backend/ROM overrides,
and correct module marker. These are config-domain checks, not a broad suite.
Evidence includes their logs, full build output, exact ELF/source identities,
fixed stack prologs/direct callees and the prior failure. Parent owns the next
live working-set/search verification; neither increased RAM nor build success
constitutes Google search acceptance.

## Candidate6: Google4096 metadata and4MiB stacks

Real search run.MxS0uTZm exhausted2048 manifest intentions at1822 live mappings,
212560 pages, requesting74 pages. Google-only manifest/extents/anonymous ledger
now4096; bootstrap/worker stacks4MiB and remaining mapping guard2MiB. Owner4MiB,
RAM2GiB and table arena2048 remain unchanged. Single integrated Spark3 build-only
`run.0c0HKbKV` passes with the parent's canonical-leaf-run optimization enabled.
Actual affected bootstrap chain2504528 bytes fits4MiB; browser metadata1381744
fits2MiB remaining guard. Full measured chains, separate prior failure, exact
source/ELF pins and limitations are in `evidence/candidate-6/`. No guest was run
by this task; ordinary/x86 policy and earlier evidence remain unchanged.

## Candidate7: integrated identity index, owned clock and8MiB owner audit

Single Spark3 build-only `run.jMIfhXtV` passes. The complete audit now includes
browser setup/enter and index-constructor/sort frames. TABLE_PAGES remains2048
while MAP/EXTENT/anonymous remain4096. Bootstrap4MiB, worker4MiB and remaining
mapping guard2MiB remain; the parent explicitly selected initial owner8MiB.
Actual bounded metadata paths fit: bootstrap2576768 bytes, browser1453984;
startup3565920 plus browser metadata5019904 fits8MiB. Exact provenance, sort-depth
basis and limitations are in `evidence/candidate-7/`. No guest was run by this task.

## Candidate8: integrated sorted virtual-intention lookup

Single Spark3 browser-speedometer build-only `run.18ikWSGL` passes. Actual
ManifestLookup4096 constructor32832 plus conservative10KiB sort bound is included
in inspect's176448-byte nested bound. Bootstrap2627984 fits4MiB; metadata1505200
fits2MiB remaining guard; startup plus metadata5071136 fits8MiB owner. Worker4MiB,
TABLE2048 and MAP4096 remain unchanged. Full source/ELF/prolog/sort evidence is in
`evidence/candidate-8/`. No guest was run by this task.

## Candidate9: Google owned-VA free-hole Arena4096

Single integrated Spark3 browser-speedometer build-only `run.I453ahQe` passes.
The larger Active creates actual main1503408/takeover1082624-byte frames;
bootstrap bound3008928 fits4MiB. Metadata1505216 fits2MiB remaining guard;
startup plus metadata5071152 fits8MiB owner. Worker4MiB/TABLE2048/MAP4096 remain.
Exact source/ELF/copy-frame evidence and earlier live diagnostic snapshot are in
`evidence/candidate-9/`. No guest or production edits by this task.

## Candidate10: aligned allocation integration

One integrated Spark3 browser-speedometer build-only `run.dHhIz2z8` passes.
Explicit aligned ABI/ledger/backend/reserve/smoke frames are retained. Bootstrap
bound3009216 fits4MiB, metadata1506528 fits2MiB remaining guard, startup plus
metadata5072464 fits8MiB owner. Worker4MiB unchanged. Exact frozen arch-check
ran once and **failed** (unregistered budgets, removal6>4, architecture dispatch);
full separate log is retained without automatic fixes. Evidence and limitations
are in `evidence/candidate-10/`. No guest by this task.

## Candidate10 corrected: fresh build and source-policy pass

Fresh build-only `run.N0sxPeFI` and its same-snapshot arch-check both pass. Earlier
candidate10 policy failure remains separate. Constructor inlines; smoke frame
704 lowers bootstrap bound to3009168 within4MiB. Other major/aligned frames and
metadata1506528/startup+metadata5072464 bounds remain unchanged. Full exact pins,
policy pass and affected-frame comparison are in `evidence/candidate-10-corrected/`.
No guest by this task.

## Candidate11: Google ARM extent8704

Actual run.ypGlVXYJ exhausted4096 partition entries requesting19 pages while
224153 pages remained free. Google-only EXTENT_LIMIT now2*MAP4096+512=8704,
accounting for occupied leases plus free fragments and finite permanent/island
headroom; no arbitrary-fragmentation guarantee or ownership change. Other
limits/profiles remain unchanged. One integrated Spark3 browser-speedometer
build-only `run.fBkQZJbU` and its frozen arch-check pass. Actual main1724592 and
acquire209088 yield bootstrap3230352 within4MiB; existing metadata/startup bounds
remain within2MiB guard/8MiB owner. Complete proof limits, pins, failed-run tail
and frame comparisons are in `evidence/candidate-11/`. No guest by this task.

## Candidate12: finite child quarantine256 and exact allocation diagnostics

Generic native-threads fatal at185 steps prompted source investigation of the
64 lifetime child TLS/TCB records. Google-only256 now retains the same quarantine;
default/live registries unchanged. New allocation-stage/count diagnostics log
powers2 and success64/65 without Host queries or registry borrows across output.
Single Spark3 build-only `run.zZm5zjwC` and frozen policy check pass. Actual setup
frame unchanged; thread allocation848/prepare928/stack336/diagnostic256 remain
inside previous stack bounds. Evidence and unconfirmed-cause caveat retained in
`evidence/candidate-12/`. Parent owns actual guest crossing validation.

## Candidate13: publicGoogle8192, completed Speedometer profile unchanged

Public Google excludes test-browser-speedometer and now selects MAP/anonymous/
VAholes8192, derived EXTENT16896, bootstrap8MiB/worker8MiB/owner16MiB/guard4MiB.
Explicit Speedometer branches retain4096/8704 and4/4/8/2MiB; RAM2GiB/TABLE2048
and all other profiles remain unchanged. One Spark3 browser-google build-only
`run.QAuZ6LC6` and its frozen policy check pass. Actual bootstrap6050448 fits8MiB;
metadata2720992 fits4MiB; startup+metadata9727552 fits16MiB. Source/ELF pins,
constructor/sort ancestry and previous Google failure remain separate in
`evidence/candidate-13/`. No guest, Speedometer rerun or GC/cache edit by this task.
