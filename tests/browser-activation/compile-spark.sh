#!/usr/bin/env bash
set -eu
case "$(hostname)" in spark-a862|spark-acb5) ;; *) exit 2;; esac
root=/home/crab/Projects/AluminOS-runs/browser-activation-0077/source
cd "$root"
export CARGO_BUILD_JOBS=8
export ALUMINOS_BROWSER_INPUTS=/home/crab/Projects/AluminOS-runs/browser-activation-0077/browser-inputs
if [ ! -d "$ALUMINOS_BROWSER_INPUTS" ]; then
  python3 toolchains/cxx/browser-inputs.py "$ALUMINOS_BROWSER_INPUTS"
fi
exec "$HOME/.cargo/bin/cargo" +nightly-2026-10-26 rustc -Zbuild-std=core,alloc -Zbuild-std-features= --locked -p aluminos-kernel --bin aluminos-kernel --release --features test-browser --target x86_64-unknown-none -j8 -- --emit=obj -Zno-link
