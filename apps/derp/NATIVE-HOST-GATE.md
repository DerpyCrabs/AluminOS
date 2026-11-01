# Native Library guest verification

`native_host.py` prepares and runs an explicitly pinned ARM capsule. Preparation
starts no VM. A capsule is single-use; a failed run is retained without rescue or
retry. The native RAM service must supply app data: host HTTP responses cannot
substitute for native file content or completion.

## Required checks

- Inspect enabled and committed server selection before recording approval.
- Bind input to the current native view, window, generation and completion.
- Measure rows only from a fresh focused body and current shell overlay, after
  the relevant response or input completion; reject dialogs and stale captures.
- Verify actual text, saved bytes, cold reads, media pixels and complete retirement.
- For file operations, require native job/clipboard receipts, exact source and
  destination paths, fresh reopened identities and preserved source semantics.
- Keep workflow retirement distinct from owned-process teardown. Neither a
  wrapper exit0 nor partial stage success establishes full acceptance.

Basic and Files have separate offline qualifiers. Files additionally requires
rename readiness, modified-selection ownership, launch handoffs, copy/move,
retargeted history and all admitted view retirements. The full Files workflow
remains unqualified; component source tests do not change that status.

## Running and replaying

Prepare with explicit invocation, template, kernel, candidate and data/host
manifest pins using `--prepare-only`; use the CLI help for the closed arguments.
Run the reviewed capsule with:

```sh
python3 -B apps/derp/native_host.py CAPSULE --run-prepared --prepared-sha256 SHA256
python3 -B apps/derp/tests/native_host_qualify.py CAPSULE NEW_OUTPUT --prepared-sha256 SHA256
```

For Files, use `apps/derp/tests/native_files_qualify.py` instead of the Basic
qualifier. Keep captures, manual inspection records, executed helpers, native
serial, QMP, immutable inputs and failed attempts under ignored artifacts.

Reopen diagnostics use caller-owned scalar observations and the existing verbose
policy. Logging runs after native guards end; nested busy observations are omitted.
There is no deferred tracing state or logging from guard destruction. These
receipts diagnose the unresolved shortcut failure; they do not fix it.
