# One-time genuine startup font diagnosis

Spark1 built only the snapshotted `Engine.cpp`, with the retained genuine
AArch64 command and headers. It replaces only `Engine.cpp.o` in
`liblagom-webview.a`. All other archive members and 75 other input archives are
byte-identical to inputs07. No entry, Fontconfig configuration, font assets,
fallback mappings or rendering implementation was changed.

Once, immediately after the original FontPlugin installation and before engine
VM startup, genuine `dbgln` emits `AluminOS-font` records:

- Direct provider lookup of Liberation Sans at 16pt and actual i/W glyph advances.
- Installed plugin generic SansSerif/Serif/Monospace names.
- Actual default and fixed font families, with default i/W advances.
- Genuine Fontconfig queries for sans-serif/serif/monospace using upstream
  query order: FcNameParse, FcConfigSubstitute, FcDefaultSubstitute, scalable=true,
  variable=false, FcFontMatch. Records include result codes, family and file.
  The newly allocated patterns/matches are destroyed after logging.

The exact APIs were read from the retained pinned FontPlugin.cpp/.h,
LibWeb/Platform/FontPlugin.h and LibGfx Font headers before implementation.
These are runtime observations, not inferred desired choices.

Spark1 inputs: `/home/crab/Projects/AluminOS-cxx-arm/inputs-08`.
Spark3 inputs: `/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-08`.
WebView archive SHA256:
`e683c94d0cd997d547cd3926942d3fda6a28afd60030d51cf6c708f4b6b59b3d`.

`prepare.py` recreates the isolated Spark1 compile/archive with full-member
preservation checks. `deploy.py` copies immutable inputs07 to new Spark3
inputs08 and replaces only the pinned archive. Originals remain intact; no
activation locks/defaults changed. Evidence retains compile command/status,
AArch64 object header, preservation/deployment manifests and source/compiler
identities. Compile passed on the first attempt; one TU, one compiler job.

This is compile/provenance evidence. The actual diagnostic output, rendering
cause and any proposed correction require the parent's genuine guest run.
No host browser, broad regression suite or new guest success is claimed here.
