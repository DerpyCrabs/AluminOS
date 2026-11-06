# Active development goal

Update Ladybird to the latest upstream commit selected at the start of the
November 2026 migration; remove obsolete plans and documentation; optimize the
A2000 display path toward sustained 120 distinct frames/s on HDMI 1280×720@120;
and implement hardware video decoding in the browser.

The selected Ladybird revision is `51ef0d743ceca25863847f8cea208c1c6f7031ce`.
This revision runs the GPU desktop on Mind; application profiles have component coverage, while complete application
interaction and editor/IME integration remain unfinished. Browser H.264 hardware decoding has
passed the short silent-clip qualification, while broader media compatibility
and sustained 120 frames/s remain unproven. See the
[migration recipe and evidence](toolchains/cxx/current/README.md).

Development constraints:

- Builds, executable tests and VMs run on Mind or the Sparks. The desktop hosts
  source editing, review, synchronization and Git commits only.
- Mind owns the A2000; Spark 2 cross-builds and runs short x86/TCG qualifications.
  Preserve personal services, Wi-Fi configuration and failed-run evidence.
- Use `scripts/remote.sh`, existing build caches and bounded checks appropriate
  to the change. Read the latest linked report before another guest run.
- Driver code must be MIT; permissive BSD/Apache libraries are allowed. Preserve
  licenses and notices; do not copy incompatible driver code.
- Preserve the native ownership architecture. Avoid monitor-specific timings,
  unnecessary pixel copies and per-frame blocking waits.

Completion requires the current browser in the actual desktop with interaction
and GPU presentation verified, measured frame production and timing (120 Hz mode
alone is insufficient), and actual browser hardware decoding on A2000. Record
limitations honestly. Keep source pins, concise summaries and reproduction
commands in reviewable files; generated evidence belongs in ignored `target/`
or `artifacts/`.
