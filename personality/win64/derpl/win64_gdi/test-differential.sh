#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
out="$(cd ../../../.. && pwd)/target/derpl-verify/win64_gdi/host"
derp="${ALUMINOS_DERPL_BIN:-$HOME/Projects/DerpL/bin/derp}"
mkdir -p "$out"
"$derp" build . --lib --release --target-dir "$out" -o "$out/libgdi.a"
"$derp" emit-rust-ffi . --module --freestanding --target-dir "$out" -o "$out/ffi.rs"
rustc --edition 2024 --crate-name aluminos_win64 --crate-type rlib ../../src/lib.rs -o "$out/libaluminos_win64.rlib"
GDI_BINDINGS="$out/ffi.rs" rustc --edition 2024 --test differential.rs \
    --extern "aluminos_win64=$out/libaluminos_win64.rlib" -L "$out" -l static=gdi -o "$out/differential"
"$out/differential"
