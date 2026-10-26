# Immutable memory probe selection — 2026-10-26

Preparatory host evidence only; no negative guest has run.

`kernel/build.rs` selects one of the six cases specified by the negative-memory
design. Each public case feature enables `test-memory`. The build script rejects
bare `test-memory`, a case without its shared feature, any pair of cases, or a
case combined with deliberate failure. Ordinary Pass/Fail emit no selection.
A selected image receives a typed constant in the generated platform source;
there is no runtime case option. No unsafe code or policy ceiling changes.

The test executes the actual build script with controlled Cargo environment
variables. All execution was on spark-2, in the isolated directory
`/home/crab/Projects/AluminOS-feature-selection/`. No local build/test or VM.

- Before correction: `python3 scripts/test-memory-feature-selection.py` ran
  three methods with 24 assertion failures; retained `red.log`.
- After correction: the same three methods passed; retained `green.log`.
- Cases cover both existing images, all six typed selections, all fifteen
  pairwise conflicts, a bare shared feature, missing shared feature and
  deliberate-failure conflict.

The shared vocabulary file has no hardware authority. Guest execution and
architecture evidence constructors are separate unfinished integration work.

Shared formatter and inactive-store adapter evidence:

- `spark-2:/home/crab/Projects/AluminOS-probe-vocabulary/`: red compile reports
  missing formatter functions, then all three exact-record tests pass.
- `spark-2:/home/crab/Projects/AluminOS-probe-common/required-red.log`: missing
  production required_pages query; required-green.log: all15 table tests pass.
- probe-red.log: adapter module absent; probe-green.log: both real-format
  adapter tests and all three formatter tests pass. That broad snapshot also
  captured an ARM agent's intentionally failing predicate test while under
  development (27 passed,1 failed); it is not aggregate acceptance.

The adapter caps genuine inactive storage to exactly one required page short,
checks zero writes and exact Capacity, or arms a single actual raw2 descriptor
write only between build and verify. No table owner escapes the helper. The
host tests check both encoders, backing mutation and failed-injection rejection.
