# Literal Fontconfig generic-family query fix

The parent guest run.Y0Fs4goA showed genuine Liberation Sans has proportional
advances (i=4.734375, W=20.125), yet selected Sans/default was Liberation Mono.
Its runtime Fontconfig query selected Mono for sans-serif while serif/monospace
selected the expected distinct families. This diagnosis preceded this change.

Spark1 reproduced the cause using Fontconfig 2.15, the same version identified
by pinned target headers, and the exact packaged fonts.conf with only the font
directory changed to the host Liberation directory:

| Query | Old parsed family | Old match | Literal API match |
| --- | --- | --- | --- |
| sans-serif | sans | Liberation Mono | Liberation Sans |
| serif | serif | Liberation Serif | Liberation Serif |
| monospace | monospace | Liberation Mono | Liberation Mono |

FcNameParse treats the unescaped hyphen as Fontconfig name-pattern syntax; it
therefore never submits the literal sans-serif alias configured by the packaged
minimal configuration. `repro.py` retains both paths and asserts these results.
This is a host native-library diagnosis, not a guest rendering test or browser
simulation. The host Fontconfig shared library and pinned target static library
are separately identified; no claim of identical builds is made. The minimal
configuration has no writable cache directory, which emits a cache warning but
does not prevent the verified query results.

The approved upstream patch changes only query construction to FcPatternCreate
plus FcPatternAddString(FC_FAMILY, literal name). All original substitutions,
defaults, scalable/variable flags, matching, destruction and fallback behavior
remain. No hardcoded final font choice or bypass is introduced. The existing
Engine diagnostic uses the same literal API to observe the corrected path.
Fonts, fonts.conf and resource archive bytes remain unchanged.

Spark1 genuine cross-compilation built exactly Engine.cpp and upstream
FontPlugin.cpp. Only those two members in liblagom-webview.a changed; all other
members and 75 input archives match inputs08. Evidence retains commands/status,
source/compiler identities, exact upstream patch and archive/deployment checks.

Spark1 inputs: `/home/crab/Projects/AluminOS-cxx-arm/inputs-09`.
Spark3 inputs: `/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-09`.
WebView SHA256:
`932a34a4c8b8c5999558098325cb6d05434816939636fc2afa27b33ce0205605`.

Recipes preserve original inputs, fail on existing new destinations and freeze
new inputs after verification. No activation defaults/locks or commits changed.
The parent must verify actual selected families and rendered proportional text
in the next genuine guest run; no such success is claimed here.
