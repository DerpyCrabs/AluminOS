#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
out="$(cd ../../../.. && pwd)/target/derpl-verify/audio_mixer"
derp="${ALUMINOS_DERPL_BIN:-$HOME/Projects/DerpL/bin/derp}"
mkdir -p "$out"
"$derp" build . --lib --release --no-alloc --target-dir "$out/host" -o "$out/libmixer.a"
"$derp" emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$out/host" -o "$out/audio_mixer_ffi.rs"
python3 -c '
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text()
body = text.split("pub(crate) mod audio_mixer {", 1)[1].split("\n}", 1)[0]
body = body.split("\n    #[test]\n", 1)[0]
pathlib.Path(sys.argv[2]).write_text(f"#[allow(dead_code)]\npub(crate) mod audio_mixer {{{body}\n}}\n")
' ../../../../kernel/src/derpl_bridge.rs "$out/derpl_bridge.rs"
rustc --edition 2024 --crate-name aluminos_audio --crate-type rlib ../../src/lib.rs -o "$out/libaluminos_audio.rlib"
OUT_DIR="$out" AM_BINDINGS="$out/audio_mixer_ffi.rs" AM_BRIDGE="$out/derpl_bridge.rs" rustc --edition 2024 --test differential.rs \
    --extern "aluminos_audio=$out/libaluminos_audio.rlib" -L "$out" -l static=mixer -o "$out/differential"
"$out/differential" --test-threads=1
