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
  all                    Run arch + pipeline + default host tests + bare-check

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
    test|host-test)
        run_test "$@"
        ;;
    bare-check|check)
        run_bare_check "$@"
        ;;
    all)
        run_arch
        run_pipeline
        run_test
        run_bare_check
        ;;
    *)
        echo "Unknown action: $action" >&2
        usage >&2
        exit 2
        ;;
esac
