# Inspection/postprocessing corrections

No build or benchmark run failed. All57 benchmark processes passed.

An initial CSV postprocessing attempt omitted the header and emitted no summary.
Corrected parsing retains the first header and removes subsequent repeated
headers; samples.csv was never modified.

An initial remote symbol scan could not find rg on Spark1. A second attempt
used grep but omitted llvm-nm's required LD_LIBRARY_PATH and suppressed stderr.
Those empty results were discarded. The successful read-only scan used:

    cd /home/crab/Projects/AluminOS-cxx-arm/refresh-14/inputs-14
    export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
    /home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/llvm-nm -A --demangle *.a allocator-bridge.o 2>native-symbol-errors.txt | grep -E 'getMemoryPool|getAllocator|frg::sharded_slab|MemoryAllocator' >native-allocator-symbols.txt

It produced475 matching lines, with empty stderr. The output is retained.
