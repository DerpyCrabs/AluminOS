#!/usr/bin/env bash
# Fast desktop edit/check/test loop without SSH/rsync overhead.
# Use scripts/remote.sh for full OS image builds, VMs, and cross-arch verification.
set -euo pipefail
export RUST_MIN_STACK="${RUST_MIN_STACK:-16777216}"
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

TOOLCHAIN="+nightly-2026-10-26"
X86_TARGET="$root/arch/x86_64/x86_64-unknown-none.json"

DEFAULT_TEST_CRATES=(
    -p aluminos-block
    -p aluminos-nvme
    -p aluminos-filesystem
    -p aluminos-win64
    -p aluminos-scheduler
    -p aluminos-memory
    -p aluminos-virtio
    -p aluminos-network
    -p aluminos-tls
)

DEFAULT_BARE_CRATES=(
    -p aluminos-block
    -p aluminos-nvme
    -p aluminos-filesystem
    -p aluminos-win64
    -p aluminos-scheduler
    -p aluminos-memory
    -p aluminos-virtio
    -p aluminos-usb
    -p aluminos-display
    -p aluminos-network
    -p aluminos-tls
    -p aluminos-hypervisor
)

usage() {
    cat <<'EOF'
Usage: scripts/local-check.sh [action] [args...]

Fast desktop checks (no SSH/rsync, full local CPU concurrency):
  arch                   Run scripts/arch-check.py
  test [cargo-args...]   Run host unit tests locally (defaults to core OS crates)
  bare-check [args...]   Check bare-metal x86_64-unknown-none release codegen
  pipeline               Run Python build-pipeline unit tests locally
  derpl                  Run DerpL fmt, check, Z3 verify, and sanitizer tests
  all                    Run arch + pipeline + derpl + default host tests + bare-check

Examples:
  scripts/local-check.sh arch
  scripts/local-check.sh test -p aluminos-block -p aluminos-filesystem
  scripts/local-check.sh test -p aluminos-block -- sched
  scripts/local-check.sh bare-check -p aluminos-block -p aluminos-nvme

Note: `aluminos-ext4` and full `aluminos-kernel` image builds require runner-cached
inputs on Mind / spark-3 — use `scripts/remote.sh` for those and for VM/hardware runs.
EOF
}

action=${1:-all}
if (($#)); then shift; fi

run_arch() {
    python3 -B "$root/scripts/arch-check.py"
}

run_pipeline() {
    python3 -B -m unittest discover -s "$root/tests/build-pipeline"
}

run_derpl() {
    local derp="${ALUMINOS_DERPL_BIN:-$HOME/Projects/DerpL/bin/derp}"
    if [[ ! -x "$derp" ]]; then
        echo "DerpL compiler not found at $derp (set ALUMINOS_DERPL_BIN)" >&2
        return 1
    fi
    local entries=()
    mapfile -t entries < <(python3 -c '
import re, pathlib
txt = pathlib.Path("kernel/build.rs").read_text()
m = re.search(r"const DERPL_CRATES:\s*&\[\(&str,\s*&str\)\]\s*=\s*&\[(.*?)\];", txt, re.S)
assert m, "DERPL_CRATES not found in kernel/build.rs"
for name, rel in re.findall(r"\(\"([^\"]+)\",\s*\"([^\"]+)\"\)", m.group(1)):
    print(f"{name}\t{rel}")
')
    local pids=() logs=() names=() rels=() entry
    for entry in "${entries[@]}"; do
        local mod="${entry%%$'\t'*}"
        local rel="${entry#*$'\t'}"
        names+=("$mod")
        rels+=("$rel")
        local dir="$root/$rel"
        local out="$root/target/derpl-verify/$mod"
        local log="$out/local-check.log"
        mkdir -p "$out"
        logs+=("$log")
        (
            set -euo pipefail
            cd "$dir"
            "$derp" fmt --check *.derp
            "$derp" check . --target-dir "$out"
            "$derp" verify . --target-dir "$out" --freestanding --no-alloc
            "$derp" test . --sanitize --target-dir "$out" -o "$out/suite"
            if [[ -d compile_fail ]]; then
                "$derp" fmt --check compile_fail/*.derp
                local f
                for f in compile_fail/*.derp; do
                    if grep -q 'DL5001' "$f"; then
                        if "$derp" verify "$f" -I . --target-dir "$out" --freestanding --no-alloc > "$out/$(basename "$f").log" 2>&1; then
                            echo "expected verify failure did not fail: $f" >&2
                            exit 1
                        fi
                    else
                        if "$derp" check "$f" -I . --target-dir "$out" > "$out/$(basename "$f").log" 2>&1; then
                            echo "expected compile failure did not fail: $f" >&2
                            exit 1
                        fi
                    fi
                done
            fi
        ) >"$log" 2>&1 &
        pids+=("$!")
    done
    local failed=0 i
    for i in "${!names[@]}"; do
        echo "==> ${rels[$i]}"
        if ! wait "${pids[$i]}"; then
            failed=1
        fi
        cat "${logs[$i]}"
    done
    return "$failed"
}

run_test() {
    local has_pkg=0 arg
    for arg in "$@"; do
        case "$arg" in
            -p|--package|--package=*) has_pkg=1; break ;;
        esac
    done
    if ((has_pkg)); then
        cargo "$TOOLCHAIN" test "$@"
    else
        cargo "$TOOLCHAIN" test "${DEFAULT_TEST_CRATES[@]}" "$@"
    fi
}

run_bare_check() {
    local has_pkg=0 arg
    for arg in "$@"; do
        case "$arg" in
            -p|--package|--package=*) has_pkg=1; break ;;
        esac
    done
    local base=(
        cargo "$TOOLCHAIN" check --release
        -Zbuild-std=core,alloc -Zbuild-std-features= -Zjson-target-spec
        --target "$X86_TARGET"
    )
    if ((has_pkg)); then
        "${base[@]}" "$@"
    else
        "${base[@]}" "${DEFAULT_BARE_CRATES[@]}" "$@"
    fi
}

case "$action" in
    -h|--help|help)
        usage
        ;;
    arch|arch-check)
        run_arch
        ;;
    pipeline)
        run_pipeline
        ;;
    derpl)
        run_derpl
        ;;
    test|host-test)
        run_test "$@"
        ;;
    bare-check|check)
        run_bare_check "$@"
        ;;
    all)
        run_arch
        run_pipeline
        run_derpl
        run_test
        run_bare_check
        ;;
    *)
        echo "Unknown action: $action" >&2
        usage >&2
        exit 2
        ;;
esac
