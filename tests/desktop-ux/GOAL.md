# Desktop UX baseline

Status: the bounded baseline and final affected x86 subset are recorded in
[RESULTS.md](RESULTS.md). Production allocation/performance fixes remain work
to do; this is not completion of the broader OS goal.

Run one substantial, reproducible desktop workflow on current ARM/KVM and
x86/KVM AluminOS. Establish concrete performance and stability problems before
optimizing. This is separate from the older, unfinished paused development goal.

## Host contract

- ARM test execution: isolated Spark lanes; x86 test execution: `ssh mind` only.
- No test executables or guest windows on the user's local desktop.
- Keep historical artifacts and failures; never change personal services or data.
- Authenticate the actual guest sources, native archives, assets, QEMU/loader/
  libraries, firmware, device topology and immutable backend/fixture input.
- Verify KVM, source/display pixel geometry, input routing and owned teardown.
  Host or tooling failures are distinct from OS/application failures.

## Workload

Start the desktop and a populated Library. Open a second Library and exercise
independent content and focus. Move and resize windows, switch among overlapping
windows and panel entries, browse files, open/rotate/original-size a PNG, close
and reopen it, open text and attempt editing/save, copy and move fixture files,
and open an ordinary HTTPS browser window. Finish with further interaction and
ordered close/cleanup. Keep independent stages runnable after a failed stage;
never turn a skipped or unsupported action into success.

Use one normal copied frontend/backend and fixture dataset for both targets.
Do not change frontend scheduling or guest algorithms to make the baseline pass.
Record differences in native candidates and existing profile instrumentation;
these results do not establish a cross-ISA CPU ranking.

## Measurements and acceptance

Record each action, QMP acceptance, real guest acknowledgement when available,
the earliest independently qualified painted result, sampler durations and
sampling uncertainty. Require relevant HTTP responses, target-window identity,
fresh changed pixels and host file bytes where applicable. A readiness marker,
old frame, selection/caret change or QMP reply is not completion.

Collect process/vCPU CPU time, memory, guest errors and lifecycle progress with
low-overhead host sampling. Sparse captures must not become a rendering workload.
Measure/report sampler cost. Save raw serial, QMP, HTTP, captures, command lines,
source/fixture manifests and machine-readable results under ignored output.

Validate tooling with executable negative controls on remote runners, then run
the same actual flow on both architectures and visually inspect key scanouts.
Deliver reproduction commands, a concise latency/resource/stability baseline,
and a prioritized list of concrete improvement targets. Do not claim full OS
acceptance or silently rerun unchanged failures until green.
