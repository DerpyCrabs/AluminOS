#!/bin/sh
# Run on Spark1 only. One compiler; no project/browser build or QEMU.
set -eu
cd "$(dirname "$0")"
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
compiler=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
python3 prepare.py
{
 uname -a
 "$compiler" --version
 sha256sum "$compiler" upstream-threads.cpp upstream-thread-types.hpp harness.cpp candidate.patch
 printf '%s\n' 'clang++ -std=c++20 -O2 -g -pthread harness.cpp -o harness'
} > environment.txt
"$compiler" -std=c++20 -O2 -g -pthread harness.cpp -o harness
./harness > results.csv
python3 - <<'PY' > summary.txt
import csv,statistics
rows=list(csv.reader(open('results.csv')))
for row in rows:
 if row[0]=='check':print(','.join(row))
med={}
for name in ('baseline','candidate'):
 vals=[int(r[3])/200000 for r in rows if r[:2]==['bench',name]]
 med[name]=statistics.median(vals)
 print(name,'samples',len(vals),'median_ns_per_pair',med[name], 'range',min(vals),max(vals))
print('microbenchmark_ratio',med['baseline']/med['candidate'])
PY
cat summary.txt
