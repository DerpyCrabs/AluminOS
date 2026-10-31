# App connections: active implementation

The copied Axum/Tokio backend currently runs on the remote host, outside the OS.
The native in-OS backend remains a required port, not an accepted capability.
Server selection must keep the old generation until close vetoes and producer
retirement complete; feed, clipboard and late work cannot cross generations.

First lifecycle batch: native feed unsubscribe now retains its subscription and
local final-reference ownership on rejection, so callers can retry. Offline
intent before the first channel is applied before its queued producer starts.
The copied build accepts only the exact previous reviewed helper for upgrades.

Spark3 verification in `/home/crab/Projects/AluminOS-apps-20261031-c2806582`:
8 native-feed tests pass (37 assertions), and the normal copied frontend build
and its registered regression suites pass. Reproduce with `apps/derp/build.py`
and the dedicated copied app/Bun arguments from README. Raw logs are retained
under `artifacts/derp/connection-feed-{red01,red02,green01,green02}.log` and
`connection-build01.log`. red01 is a missing-helper setup error; red02 reproduces
the two behavioral failures; green01 preserves an over-eager online update
caught by the regression. These are actual copied helper/Effect contracts, not
rendered guest acceptance. Live disconnection/reconnection and generation
selection still require guest gates.
