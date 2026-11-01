# Descendant retirement regression

`ShellView::close` uses the public descendant-document cleanup operation before
destroying a fully-active top-level traversable. Missing/inactive documents retain
the direct fallback. Request cancellation, renderer join, collection and FIFO
retirement ordering remain unchanged.

Run `python3 -B tests/shell-retirement/test_lifecycle.py` on mind. The fixture
executes the real close/collector/barrier source with controlled GC, HTTP and
queue boundaries; it is not actual HTTPS or LibGC execution. Consumed original
source fixtures provide the failing preimage. Generated sources, binaries and
logs go under ignored `target/shell-retirement/`. An actual guest close and
surviving primary input must be verified separately.
