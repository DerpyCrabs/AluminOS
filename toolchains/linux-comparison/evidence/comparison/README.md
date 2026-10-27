# ARM Linux and AluminOS: Speedometer 2.0

Both are actual ARM/KVM guest runs of the pinned official workload, default 10 iterations/16 suites/480 steps, 1 vCPU and 960×668 content viewport at DPR 1.

| Platform | Official runs/min | Mean of retained iterations | Sample standard deviation |
|---|---:|---:|---:|
| AluminOS | 7.046 | 7.046321 | 0.590296 |
| Ubuntu ARM64 | 30.49 | 30.492474 | 4.223821 |

Linux/AluminOS score ratio: **4.327×** (higher score is faster). AluminOS used 2 GiB; Linux used 8 GiB as requested after its 2 GiB run was OOM-killed. These are two completed runs, each containing ten iterations; no broader repeatability claim is made.

This compares the platform stacks. Linux uses Qt, native processes, glibc/libstdc++, and a software virtio display; AluminOS uses its native frontend, cooperative runtime, mlibc/libc++ and ramfb. AluminOS mapping/GC/allocator diagnostics were enabled. Same engine revision/compiler/O3/CPU painting does not isolate kernel cost. The Linux fixture also queues excess connections behind the same four workers; the original native fixture closed excess admissions. Both logs contain 30 Inferno `_unmounted` exceptions, and the optional shared `/resources/statistics.js` asset was not served, leaving the official confidence field empty. These are completed official runs with retained original timings, not clean compatibility passes or an isolated kernel measurement. See build/runtime provenance for exact patches, dependencies and flags.

## Per-suite mean elapsed time

Times are original official suite totals averaged across the ten retained iterations. Ratio above1 means AluminOS took longer.

| Suite | AluminOS ms | Linux ms | AluminOS/Linux time |
|---|---:|---:|---:|
| VanillaJS-TodoMVC | 6148.30 | 337.34 | 18.226× |
| Vanilla-ES2015-TodoMVC | 6200.08 | 334.27 | 18.548× |
| Vanilla-ES2015-Babel-Webpack-TodoMVC | 6631.91 | 425.75 | 15.577× |
| React-TodoMVC | 2222.76 | 853.11 | 2.605× |
| React-Redux-TodoMVC | 3788.75 | 2249.33 | 1.684× |
| EmberJS-TodoMVC | 2273.08 | 1125.29 | 2.020× |
| EmberJS-Debug-TodoMVC | 6474.47 | 2907.78 | 2.227× |
| BackboneJS-TodoMVC | 2100.26 | 329.00 | 6.384× |
| AngularJS-TodoMVC | 3002.11 | 1375.89 | 2.182× |
| Angular2-TypeScript-TodoMVC | 736.18 | 312.20 | 2.358× |
| VueJS-TodoMVC | 756.11 | 301.04 | 2.512× |
| jQuery-TodoMVC | 16848.92 | 2667.96 | 6.315× |
| Preact-TodoMVC | 662.21 | 173.57 | 3.815× |
| Inferno-TodoMVC | 1437.02 | 615.88 | 2.333× |
| Elm-TodoMVC | 4090.89 | 2074.09 | 1.972× |
| Flight-TodoMVC | 3308.71 | 404.45 | 8.181× |

## Iteration scores

| Iteration | AluminOS | Linux |
|---|---:|---:|
| 1 | 8.491789 | 38.250834 |
| 2 | 7.286456 | 34.220142 |
| 3 | 7.384545 | 33.832553 |
| 4 | 6.947879 | 31.969830 |
| 5 | 6.743559 | 30.199990 |
| 6 | 6.678724 | 29.781764 |
| 7 | 7.049831 | 28.969585 |
| 8 | 6.640070 | 27.889691 |
| 9 | 6.854574 | 25.619126 |
| 10 | 6.385787 | 24.191225 |
