# Shared system build verification

The same runner builds, publishes and tests the configured hardware in
`scripts/machines.json`. Mind uses x86_64 and NVIDIA passthrough; Sparks use
ARM64 and virtual graphics. Application selection must not change the kernel.

Run runner regressions on either architecture:

```sh
scripts/remote.sh system-check --machine spark-3
scripts/remote.sh system-check --machine mind
```

These cover machine routing, publication, source synchronization, cache reuse,
input validation and report collection. They do not establish guest acceptance.
Build and run the affected workflow on both machines before marking work complete:

```sh
scripts/remote.sh build --machine spark-3
scripts/remote.sh run --machine spark-3 --case browser
scripts/remote.sh build --machine mind
scripts/remote.sh run --machine mind --case browser
```

Use the same source revision on both. Read each runner's
`target/remote-evidence/NAME/latest.json` and its linked report; final host
validation, interaction and ordinary shutdown must pass. Failed runs and raw
measurements remain in ignored evidence directories. Historical benchmark output
is retained under `artifacts/build-performance/` and `target/remote-evidence/`;
it does not qualify the current image.
