X86 visibility derivative, Spark2, 2026-10-27.
Runner: /tmp/aluminos-browser-visible-guest-01
Invocation: run-1793057976943003262-965076
Guest: x86_64-browser-1793057979060819937-965076
ELF: 22c3d27e2e38db4b9bbb1ff2851e0b54a8917a933e8db6ead98843ff8ef5fdb1

One NativeView.cpp archive member changed: declare the actual displayed window
Visible through the upstream traversable API. Rust/kernel sources remain those
of overlay-proof; exact archive delta, build and layout logs are under
/tmp/aluminos-browser-visibility-01 and copied toolchains/cxx/browser-visibility.
The diagnostic invocation's source manifest describes its host harness, not a
claim that it rebuilt this ELF. Full linked-input provenance is retained remotely.

The 280-second real QMP capture now shows the native browser desktop window and
white content surface (32,32..992,736), unlike the previous bootstrap panels.
The lossless PNG was visually inspected. Host received genuine /browser request
and sent 200 with nonce 0e792dcd5b634a9e7eba114cfb05aadc. HTML content is NOT visible.
Late register samples 12..15 show dispatcher idle. The 290-second timeout,
bootstrap-pixel mismatch, and unavailable Browser verifier remain failures.
No page-rendering, IME or clipboard acceptance claimed.

Next diagnostic reports actual owned HTTP completion status/body length/error
at the C++ callback boundary, without changing deadlines or delivery semantics.
