# Derp host library and native app policy

Status: implementation in progress; not acceptance.

Derp's existing EffectWeb/effect 4 frontend and Rust backend remain external
reference inputs. An ignored dedicated copy runs the backend on the assigned
ARM host. Its library paths refer to that host's configured media roots. They
are not native guest filesystem paths. Normal app HTTP is permitted at this
host/guest boundary; it must never carry native window/clipboard commands.

`apps/derp` owns typed app targets, ready/close-flush handshakes and owned
file-clipboard values. Repeated opens create distinct identities; failed flush
preserves the previous phase, stale tokens cannot close a later incarnation,
and the last twenty closed targets are retained. Clipboard generations prevent
late transfer completion from erasing a replacement. Cut only clears after
successful completion. Native calls stay synchronous on the UI owner.

The shell Registry owns retained window geometry and non-reused ViewIds. Its
adapter must bind those IDs to app lifecycle; no second geometry/window owner.
The UI-only JS embedding must install derpDesktop through real host callables.
The legacy browser never receives privileged bindings and engine archives and
algorithms stay unchanged. This is composition, not a security boundary.

A test-only loopback backend proxy in the authenticated HTTPS fixture permits
real app compatibility diagnostics with the frozen singleton browser. It does
not implement native service RPC. Such a run proves only what its rendered
output and physical interactions demonstrate. Audio, video, guest file picking,
downloads, export, native binding and multiple live views require separate gates.
