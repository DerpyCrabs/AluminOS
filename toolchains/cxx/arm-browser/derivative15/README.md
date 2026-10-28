# Isolated full C/C++ closure reconstruction

This is a build candidate, not an accepted derivative. Active input14 and its
locks remain unchanged. See ADR0103 and recipe/build-plan.md.

`recipe/prepare-sources.py /ABSENT/ISOLATED/OUTPUT` authenticates the pinned
recipe and download bytes, extracts fresh sources, applies the exact patch
chain and accepted ARM overlays, and records the resulting source manifest.
It reuses authenticated download archives only; configured historical sources
and generated headers are never used as build inputs. Spark2 only.

`recipe/build-closure.sh /PREPARED/ROOT` builds the strict baseline by default
with four jobs. `ALUMINOS_NORMAL_RAM=1` selects the candidate C/C++ policy in a
separate prepared root. Recipes and policy are fixed per root. Stage attempts,
outputs and statuses are retained; explicit `--resume` can skip successful
stages only under the same recipe/policy. No activation is performed.

The driver installs accepted libc/sysdeps/allocator headers before compilation,
recreates generated headers through configuration, builds the full dependency
stack, and collects the ordered76 archives plus allocator bridge. Source-only
preparation still records its original `full_closure_ready: false`. Subsequent
builds link and run genuine browser guests, but complete member/command coverage
remains an explicit audit obligation.

Preparation attempts on Spark2 are retained separately:
- `AluminOS-closure15-strict`: failed because GNU patch reverse dry-runs could
  auto-switch to forward and falsely report prerequisite patches installed.
- `AluminOS-closure15-strict02`: passed that correction, then rejected the later
  shared adapter against historical quit-layer pins.
- `AluminOS-closure15-strict03`: accepted ARM adapter14 selected explicitly;
  clean source preparation completed.
- `AluminOS-closure15-strict04`: prepared with libc fine-section policy; build
  launch failed before compilation because the source-only recipe omitted build
  script pins.
- `AluminOS-closure15-strict05`: compilation reached libc, then failed on the
  missing accepted retention-log.h installation.
- `AluminOS-closure15-strict06`: installs that header for libc and GC; full
  build completed. Initial collection exposed the missing LibDNS target;
  explicit pinned LibDNS build and fresh collection succeeded. Both attempts
  are retained. Future recipes request LibDNS directly.
- `AluminOS-closure15-normal01`: identical prepared recipe, separate work tree
  and sysroot, ordinary-RAM policy. Full build completed with the same separate
  LibDNS correction. Builds used four jobs each, eight aggregate.

Both policies produce76 archives/7026 ELF members.4698 C/C++ compile records
per build pass the policy audit; GN/Make per-TU and complete member-source mapping
remain uncovered. Raw large manifests are retained locally as lossless `.gz`
files, with hashes of the original and compressed bytes.

Real Google HTTPS, keyboard search and physical scrolling pass manual review in
strict run.zAXl9nqM and normal run.LsqkWJCE. Strict Speedometer run.7GETYYtp
completed all480 steps with displayed24.13 runs/minute and the same30 known
Inferno errors. Normal run.vdlhtbTD also completes all480 steps at24.37, with
the same errors. This single pair is~1% higher, not a robust gain or Linux parity.
Automated unverified outcomes remain separate from manual guest evidence.

Read-only comparison of clean03 Ladybird/mlibc against historical Spark2 source
found only accepted overlays, intentional surface CMake definitions and ignored
Python bytecode. This is evidence against losing unrecorded source changes in
those trees, not a proof of complete binary equivalence. There is no refresh05:
diagnostic-05 is a separate branch and is not part of the accepted lineage.

Guest trial selection is explicit and separate from activation. After artifact
audit, `recipe/package-trial.py` produces an immutable candidate bundle. Transfer
it to Spark3's `/home/crab/Projects/AluminOS-cxx-trials/<id>/`, retaining its
printed descriptor SHA256. The focused wrapper accepts
`--browser-candidate <id>@<sha256>` for ARM browser cases. The frozen trial
records `selection: candidate` and `accepted: false`; bad pins fail without
falling back to accepted inputs. Default runs continue using unchanged input14.
The candidate evidence retains incomplete audit coverage explicitly; a successful
freeze is not a declaration of browser or complete build-provenance acceptance.
