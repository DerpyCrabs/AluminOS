# Deterministic QMP fixtures

`qmp-quit-tail.txt` models an explicit host quit, its SHUTDOWN event and matching
acknowledgement. The QMP unit test replays it and injects a connection reset after
the final byte, checking that accepted transport teardown still cannot establish
display or benchmark acceptance. IDs and field ordering are fixed test inputs.

This is synthetic protocol input, not a captured benchmark run. Original raw run
output remains in ignored evidence storage; fresh checkouts do not need it to
compile or run tests.
