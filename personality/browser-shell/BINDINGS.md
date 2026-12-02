# Direct JS binding factory

`install_bindings(realm, global, view_id, object_name, methods)` installs one
native JS object for a UI-only view. Every Method has an explicit name, arity and
static function pointer. The JS callback captures only its numeric view identity
and function pointer; property names are copied into the JS objects. There are
no captured untraced GC pointers or byte-framed service messages. Method handlers
validate that their native view is still live before acting. This is not a
security boundary; all components share one process/address space/privilege.

Owner-only, after VM initialization. Method functions have component lifetime.
Arguments are borrowed from VM for the callback; handlers copy any data they
retain, end native state borrows before invoking JS, and enqueue asynchronous
native work with typed owned captures.

ARM compile verification: spark-2 dedicated
`~/Projects/AluminOS-shell-ec5c1a1b`, clang19 native closure flags from
`/home/crab/Projects/AluminOS-closure15-normal01/work/build/aarch64-browser/compile_commands.json`
(NativeView translation-unit command), read-only headers/sysroot/compiler.
`artifacts/shell/embedding-compile03.log` retains the exact command; output is
`target/shell-embedding/Bindings.o`, ELF AArch64. The same sources also compiled
and linked in immutable shell startup candidate
`target/xtask/logs/run-1793398861368166147-3224323/`.
The source manifest authenticates the binding files used by that build.

This narrow checkpoint is a compiled factory, not complete shell startup,
multiview, app lifecycle or UI acceptance. Derp-specific schemas/handlers belong
to the app binding, never this generic factory. The unfinished embedding remains
separate until the actual guest interaction gates pass.

## Context menus

The context-menu document receives `window.aluminosMenu`. `open(x, y, items)`
accepts viewport-local CSS coordinates and returns a request token, or `null`
when admission fails. Items contain a unique positive `id`, a nonempty `label`,
optional `disabled`, and optional `children`. A request is bounded to 256 items,
eight submenu levels and 4096 UTF-8 bytes per label. Invalid trees are rejected
as a whole. Applications receive one `aluminos-menu` CustomEvent with
`detail: { token, id }`; `id: 0` means dismissal/admission failure. Match the token
before applying an action. Closing/navigating the originating document retires
its menu without invoking a replacement document.

Menu documents load `resource://ladybird/desktop/context-menu.html` and use `snapshot()`,
`choose(id, rowY)` and `dismiss()`. After constructing and focusing their DOM,
they call `ready()`. Earlier display-list captures retain an invalid configure
token, so a late about:blank raster cannot acquire input or replace the menu. `rowY` is the actual visible row coordinate,
including scrolling. User labels are text nodes, never interpolated HTML.
Menus and nested menus have fresh native surface identities, local viewports,
retained frames and parent-relative placement. Their input becomes active only
when their matching raster is published. The compositor owns edge constraints,
stacking, outside-click dismissal and Escape/Tab consumption, including the key
or button release. An outside dismissal never activates the covered document.

The built-in integrations are desktop-background and window-title menus and
Ladybird's browser/link/image context-menu requests. Application-defined DOM
popovers keep their ordinary web semantics: applications use `open()` to request
an OS context surface instead of rendering their own DOM menu. This API does not
serialize or copy a live DOM subtree into another document.
