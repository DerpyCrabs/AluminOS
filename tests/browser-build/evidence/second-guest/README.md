Second x86 browser diagnostic, Spark2, 2026-10-27.

Remote `/tmp/aluminos-browser-second.8p17p77S`, invocation
`run-1793055919265584551-574330`, guest
`x86_64-browser-1793055921429531294-574330`.

Fresh-output corrected ELF SHA256:
`ca738582d028bbf6b825bbeb6ca41c2244e912e3eb1b558fffa3aeffff2c881f`.
Kernel source and build evidence are retained separately at
`/tmp/aluminos-browser-callbacks.pJkFOnEr/frozen-source`,
`source-manifest.json`, `fresh-link.log`, and `fresh-layout.log`.
The manifest in this guest directory describes the diagnostic host snapshot.

Passed the prior callback gate, then reached actual owned-task dispatch,
resource setup, TLS publication, constructors and real browser entry. Serial
reports Fontconfig cannot open `/res/fonts.conf`. The bounded 90-second run
expired. No browser acceptance and no authenticated browser page response.

The 45-second diagnostic QMP capture contains only the earlier two-panel
bootstrap screen. Its old panel pixel checks pass, but browser acceptance
correctly remains unavailable; this is **not a rendered browser**. PNG is a
lossless local conversion of the actual PPM for inspection.

Pinned Fontconfig FcOpen adds O_LARGEFILE (x86 mlibc 0100000); native ABI flag
validation rejected it. A separate focused red/green regression now admits
that flag using existing 64-bit native offsets and still rejects O_DIRECT.
Its actual guest effect remains a later experiment.

VARS, private HTTPS key and duplicate firmware/QEMU/ROM files omitted locally.
