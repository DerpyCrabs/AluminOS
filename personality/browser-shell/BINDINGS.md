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
