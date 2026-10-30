# UI-only Ladybird embedding (in progress)

ShellView is a separate PageClient fork of the first-party derivative14 adapter.
It shares the existing main-thread VM and immutable engine libraries; it does not
initialize another VM, change NativeView, or patch ordinary browser windows.

`ShellView::InstallBindings` receives the new document's Realm, global object and
view ID before parsing scripts. Apps install their own named objects using
`install_bindings` and a static Method table. Native callbacks capture only view
ID and a function pointer; no untraced JS pointers or borrowed spans survive.
Callbacks validate live view identity in their native service before work. This
is a direct native call within the same process/address space/privilege level.

The owner roots each ShellView through close and retirement. `close` stops
publication and destroys the traversable; it does not grant producer-stopped
proof. `collect_retired` waits for Navigable GC/renderer join, then an owner FIFO
callback barrier establishes `stopped(view)`. Only then may native Registry and
surface ownership be revoked. `forget_stopped` releases that proof afterward.
Actual close/drain guest acceptance remains pending. See ADR0128 for contracts.

`open_url` accepts bounded HTTPS UTF-8 and a component-lifetime installer/profile.
It validates before producer creation, consumes instantiated identities even on
failure, and uses ordinary Page.load. SessionStorage remains per-view. All calls
run on the engine owner outside State/Desktop borrows and native masks.

Current scoped guest evidence: real EffectWeb panel, populated retained Google
body and physically opened launcher in the same QMP screendump. The NativeBridge
still reports bootstrap metadata and explicitly rejects unsupported methods.
Factory retirement, further views/apps, full chrome and teardown remain open.

Compile in the dedicated runner tree (generated output stays ignored):

```
LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu \
python3 personality/browser-shell/compile.py \
 /home/crab/Projects/AluminOS-closure15-normal01/work/build/aarch64-browser/compile_commands.json \
 target/shell-embedding
```
