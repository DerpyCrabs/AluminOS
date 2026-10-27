# Displayed native window visibility

The native frontend creates a traversable with LibWeb's default Hidden state.
Pinned `HTML/EventLoop/EventLoop.cpp::update_the_rendering` filters hidden
documents even though `Navigable::has_a_rendering_opportunity` returns true.
The upstream WebContent visibility handler forwards the host's window state to
`TraversableNavigable::set_system_visibility_state`; HeadlessWebView uses Visible
on restore. Our one initial displayed window must make the same declaration.

The shared NativeView now sets Visible after creating its traversable, before
resize schedules rendering. This changes neither document contents nor paint
callbacks and does not synthesize pixels. Future minimize/hide lifecycle work
must update visibility correspondingly.

`build.py OUTPUT` runs only on Spark2. It takes the frozen pre-interaction
NativeView source, adds precisely the visibility call, rebuilds one member and
compares every archive member. This permits an isolated rendering experiment
without selecting the separately compiled Interaction class-layout derivative.
Old archives and source remain untouched. The shared current NativeView carries
the same correction for later combined integration.

2026-10-27: one-object compilation and full 76-archive x86 release link passed.
The unchanged production ELF layout checker passed. Artifacts and commands:
`spark-2:/tmp/aluminos-browser-visibility-01/`.
ELF SHA256 `22c3d27e2e38db4b9bbb1ff2851e0b54a8917a933e8db6ead98843ff8ef5fdb1`.
Kernel Rust/linker source is unchanged from the retained overlay-proof build;
`inputs/inputs-manifest.json` identifies the one replacement archive. The guest
experiment is diagnostic and retains the unconditional unavailable browser
acceptance gate. No rendering success claimed before inspecting its capture.

## Rendering cadence correction

The visibility-only guest presents a real white browser surface; the next actual
response-callback diagnostic proves headers=200, body=2002 bytes and finish=0 for
the host page, but the surface stays blank. Upstream
`Services/WebContent/PageClient.cpp:74..81` creates and starts a repeating paint
refresh timer; NativeView omitted it and requested rendering only at resize.

`refresh.py OUTPUT` is a separate preserved derivative. It adds the same 16ms
`Core::Timer` scheduling and explicit stop/release on close. Its callback captures
no view pointer and only calls the genuine LibWeb rendering scheduler. The timer
is owned by NativeView. Both NativeView.cpp.o and Engine.cpp.o are rebuilt against
the isolated updated header because object allocation must use the new size.
All other members are byte-identical. This is cadence wiring, not forced paint,
synthetic page content or bypassed visibility/backpressure. The shared
Interaction-capable NativeView carries the same two corrections for later
combined integration; frozen Interaction archive pins remain unchanged.

The refresh derivative full x86 link/layout pass produced ELF
`7661f4edb12afbd1abb4d59f2987d5f04687c4aba16c1961e92c88901e51a276`.
The actual guest receives the complete main HTML response, then explicitly
terminates via BROWSER fatal. It is not accepted. See retained
`tests/browser-build/evidence/refresh-guest` and the next boundary-tag diagnostic;
no failing admission or ownership check has been relaxed.
