# Repository instructions

## Tests and generated artifacts

- Implement regression tests for changed behavior and verify the requested
  outcome. Logs and screenshots are supporting artifacts, not substitutes for
  executable tests.
- Write generated run output under ignored `target/` or `artifacts/`, or to an
  external archive. This includes traces, screenshots, per-event measurements,
  offline replay output, source manifests and captured command transcripts.
  Do not create new source-tree evidence directories for generated output.
- Keep only concise result summaries, reproduction commands and artifact
  locations in reviewable documentation. Do not paste raw logs or repeated
  per-run JSON into documentation or the diff.
- Preserve raw data needed to reproduce a conclusion in an ignored or external
  archive. Do not delete failed runs or unfavorable results to improve a claim.
- Before handing work back, inspect both `git diff --stat` and
  `git ls-files --others --exclude-standard`. The diff stat omits untracked
  files: check their sizes and contents too. Move generated output out of the
  reviewable file set and verify the ignore rule before reporting completion.
- Do not force-add generated output. Small, deterministic test fixtures belong
  in an explicitly named fixtures directory and must be consumed by a test;
  a benchmark run dump is not a test fixture.

## Verification

- Verify behavior, not just compilation. For UI changes, exercise the affected
  interaction and inspect its rendered result.
- Repeat passing checks only after relevant changes or new evidence. Diagnose
  runs that substantially exceed their normal duration.
