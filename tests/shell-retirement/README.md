# Window retirement

The current Ladybird port uses ordered WebContent discard and compositor
retirement barriers. Its real component coverage is in
`toolchains/cxx/current/fixtures/browser.cpp`; see the current port README for
build and guest commands. The January ShellView/GC-boundary extraction tests
were removed with their implementation. Historical run artifacts remain under
`target/`; they do not qualify the new engine.

`browser_close.py` and `test_browser_close.py` exercise the host-side close
interaction and remain independent of the removed embedding.
