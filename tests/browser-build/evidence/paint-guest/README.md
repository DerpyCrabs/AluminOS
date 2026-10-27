X86 late-paint diagnostic, Spark2, 2026-10-27.

Runner: /tmp/aluminos-browser-paint.ZTthdbsl
Invocation: run-1793057392471305908-857320
Guest: x86_64-browser-1793057394800873576-857320
ELF: 06c561ee9b972a87c58d31a85ee30519ec4c432b1a58e24329512cdf463ff696
Kernel source/build provenance remains overlay-proof under
/tmp/aluminos-browser-callbacks.pJkFOnEr/. Guest source-manifest is the
isolated diagnostic harness, not a claim that it rebuilt this kernel.

Same frozen image, later register samples and capture: the 280-second actual
PPM still shows bootstrap panels (visually inspected). Browser entry returns 0
and enters its pump; later samples include dispatcher idle after CSS prototype
initialization. Timeout at 290 seconds and explicit unavailable browser verifier
remain failures. No browser or input acceptance claimed.

Source inspection identified a concrete frontend omission: traversables default
to Hidden; EventLoop::update_the_rendering excludes document.hidden(); NativeView
never declares its displayed window Visible. The existing upstream frontend uses
TraversableNavigable::set_system_visibility_state. A separate one-object
visibility derivative is being built; this run is preserved unchanged.
