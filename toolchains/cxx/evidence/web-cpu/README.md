# Native CPU browser evidence — 2026-10-26

All builds/checks ran on Spark 2 (`spark-a862`), at most eight build jobs, in
`/home/crab/Projects/AluminOS-cxx-entry`. No target executable ran.

- `webgl-before.log`: focused red check, feature not explicitly disabled.
- `*-webgl-check.log`: green checks for both targets: disabled implementation/
  exposure, genuine nullable bindings and four real canvas objects.
- `<arch>/canvas-objects.json`: native ELF machine, size and SHA256 of those
  objects; `generated-cpu-bindings.json` identifies exact generated outputs.
- `*-audit/archives.json`: 22 Ladybird + 49 dependency archives per architecture,
  all genuine native ELF relocatable members, with complete artifact hashes.
- `*-audit/*-link.log`, commands/status and inventories: all strict whole-root
  links fail. Gfx/HTTP/Media leave 108 personality imports plus 11/2/6 legacy IPC
  symbols respectively. No other GPU/codec/POSIX/compiler/loader gap remains.
- `*-link-before/`: earlier exact links that exposed CPU Skia path/GPU references,
  FFmpeg film-grain helper and process auxiliary-vector assumptions.
- `*-full-probe.log/.status`: both full Web configurations reject the serialized
  worker endpoint generator at the required typed native service seam (exit 1).
  The earlier `full-before.log` is an interrupted exploratory build, not success.
- `dav1d-before.log`, `png-target-before.log`, `highway-tool-before.log`,
  `ffmpeg-math-before.log`: original failures before the recorded fixes.
- `<arch>/ffmpeg/`: exact codec/feature configuration and native libc definition
  inventory used for compile-based feature checks; no process auxv assumption.
- `patch-reconstruction.log`: ten upstream trees match clean pinned archives plus
  ordered patches byte for byte. `prepare.log` records verified source reuse.
- `apng-provenance.json`: exact official APNG patch URL/digest and vcpkg port tree.
- `syntax-check.log`: recipe syntax checks, run remotely.

`log-index.json` hashes complete remote logs. `*.tail.txt` files are labeled
excerpts; their originals remain under `logs/web-cpu` on Spark 2. Some logs show
incremental rebuilds. Failed-link inventories are intentionally not successful
native-runtime tests. No section GC, undefined-symbol suppression, dummy archive
or fabricated feature implementation was used.

Reproduce with [BROWSER.md](../../BROWSER.md). Parent work is specified in
[BROWSER-SERVICES.md](../../../../personality/libc/BROWSER-SERVICES.md). Full
LibWeb/LibWebView archives and browser execution remain pending that native port.
