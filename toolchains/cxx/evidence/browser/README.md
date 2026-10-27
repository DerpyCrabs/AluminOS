# Browser archive evidence — 2026-10-26

Produced on Spark 2 (`spark-a862`) in `/home/crab/Projects/AluminOS-cxx-entry`,
with at most eight build jobs. No target execution was performed.

Each architecture directory contains:

- `audit/archives.json`: SHA256, byte size, ELF architecture and member count for
  19 complete Ladybird archives and 26 real dependency archives.
- `audit/*-link-command.json`, logs and status: strict static whole-root links.
  Exit 1 is expected: engine/JS retain 108 personality imports; CPU/font Skia and
  SDL retain 107. The corresponding other-unresolved lists are empty.
- `audit/web-*-objects.json`: eight syntax/entity and three encoding/WebIDL
  objects, deliberately not a LibWeb archive.
- `generated-binding-headers.json`: paths and hashes of 1,093 generated headers.
- `web-full-probe.log` and `.status`: real full-Web configure failure at ANGLE,
  after locating Fontconfig, native CPU Skia and SDL.
- Capability inventories backed by target definitions, and selected original
  failures before fixes. These are compile/link evidence, not service tests.

`patch-reconstruction.txt` records clean archive plus ordered patch comparisons
against all eight modified upstream trees. `prepare.log` records pinned source
preparation. `log-index.json` hashes the full remote log files. Files ending in
`.tail.txt` are explicitly abbreviated; the full logs remain under
`logs/browser` on Spark 2. Some final stage logs describe incremental rebuilds.
The native archive manifests identify the resulting complete artifacts.

Reproduction, feature limits and license provenance: [BROWSER.md](../../BROWSER.md).
No successful executable link, TLS initialization, HTTPS page, full LibWeb or
LibWebView runtime is claimed. Personality C FFI imports remain implemented
above typed native services, never as a POSIX kernel interface.
