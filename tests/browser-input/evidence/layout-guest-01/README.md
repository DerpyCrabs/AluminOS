# Corrected-layout x86 browser diagnostic

Spark2 invocation `run-1793064789648125900-2223483`, guest
`x86_64-browser-1793064791796961019-2223483`, retained under
`/tmp/aluminos-browser-input-layout-guest-01/target/xtask/logs/`.
Exact reused ELF SHA256:
`23a1cf08bb44d3296ecb00ca2a5bc1da3eb34585aee584cf7a9d798674ca6eb8`.
Build/source/archive provenance is in the adjacent `layout-01` evidence and the
layout source audit. This was a diagnostic reused-ELF run, not a fresh production
Browser acceptance invocation.

The single QMP pump delivered all 38 ordered physical input commands. Its actual
baseline, acute-preedit and final scanout barriers passed. The retained PPMs were
viewed: preedit shows caf plus transient acute and blue underline; final shows
café in both genuine Ladybird textareas and the page's green equality indicator.
The page came from the real host HTTPS fixture. Earlier unset paste, empty undo
and cancelled beforeinput returned the recorded ordinary rejection statuses
without terminating the browser. No DOM injection was used.

Overall harness result remains FAILURE: after the final barrier and acknowledged
host-qmp-quit, transport returned Connection reset by peer (os error 104).
`final/layout-session.log` preserves that result; it is not converted to a pass.
The diagnostic also retains the explicit unavailable Browser acceptance gate.
A fresh production one-command verifier and runtime acceptance remain required.

`final/` holds original serial/QMP/check logs and actual PPM captures; PNG files
are lossless viewing conversions. The earlier preedit-live capture preceded the
successful barrier and is not the final result. No extra guest was launched to
repeat these passing interaction checks.
