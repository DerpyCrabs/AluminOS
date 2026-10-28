#!/usr/bin/env bash
# Fresh dedicated tree per invocation; this wrapper uses the configured build runners.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
action=${1:-test}
if (($#)); then shift; fi
target=all
timeout=120
image_case=
browser_candidate=
if [[ "$action" == demo ]]; then
    target=x86_64
    timeout=440
    image_case=browser
fi
while (($#)); do
    case "$1" in
        --target) target=${2:?missing target}; shift 2 ;;
        --case) image_case=${2:?missing case}; shift 2 ;;
        --timeout) timeout=${2:?missing timeout}; shift 2 ;;
        --browser-candidate) browser_candidate=${2:?missing id@sha256}; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
case "$action" in demo|build|run|test|host-test|arch-check) ;; *) echo 'Use demo, build, run, test, host-test or arch-check' >&2; exit 2 ;; esac
case "$target" in aarch64|x86_64|all) ;; *) echo 'Invalid target' >&2; exit 2 ;; esac
case "$image_case" in ""|pass|fail|component-fatal|capacity|malformed-table|write-text|write-rodata|execute-data|retired-alias|display|input|threads|text|network|cxx|browser|browser-google|browser-speedometer|mapping-benchmark|memory-compare|owner-ledger) ;; *) echo 'Invalid image case' >&2; exit 2 ;; esac
[[ "$timeout" =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid timeout' >&2; exit 2; }
if [[ -n "$browser_candidate" ]]; then
    [[ "$browser_candidate" =~ ^[a-zA-Z0-9_-]+@[0-9a-f]{64}$ && "$target" == aarch64 ]] || { echo 'Candidate requires aarch64 and id@sha256' >&2; exit 2; }
    case "$action:$image_case" in build:browser*|run:browser*|test:browser*|build:mapping-benchmark|run:mapping-benchmark|test:mapping-benchmark|build:memory-compare|run:memory-compare|test:memory-compare|build:owner-ledger|run:owner-ledger|test:owner-ledger) ;; *) echo 'Candidate requires a browser image build/run/test' >&2; exit 2;; esac
fi
if [[ "$action" == demo && ( "$target" != x86_64 || "$image_case" != browser ) ]]; then
    echo 'demo requires x86_64 and the complete browser image' >&2; exit 2
fi
if [[ ( "$image_case" == browser-google || "$image_case" == browser-speedometer || "$image_case" == mapping-benchmark || "$image_case" == memory-compare || "$image_case" == owner-ledger ) && "$target" != aarch64 ]]; then
    echo "$image_case requires explicit --target aarch64" >&2; exit 2
fi
if [[ "$image_case" == cxx && "$target" != x86_64 ]]; then
    echo "$image_case requires explicit --target x86_64" >&2; exit 2
fi
if [[ "$action" == run && ( "$target" == all || -z "$image_case" ) ]]; then
    echo 'run requires one explicit --target and --case; skips host suites' >&2; exit 2
fi
run_one() {
    local arch=$1 runner remote status=0 evidence
    case "$arch" in aarch64) runner=spark-3 ;; x86_64) runner=spark-2 ;; esac
    remote=$(ssh -o BatchMode=yes "$runner" 'mkdir -p "$HOME/Projects/AluminOS-runs"; mktemp -d "$HOME/Projects/AluminOS-runs/run.XXXXXXXX"') || return $?
    [[ "$remote" =~ ^/home/crab/Projects/AluminOS-runs/run\.[a-zA-Z0-9]+$ ]] || { echo 'Unexpected remote directory' >&2; return 1; }
    echo "Runner: $runner; checkout: $remote"
    rsync -a --exclude=/.git --exclude=/target --exclude=/.venv --exclude=/__pycache__ --exclude='*.pyc' "$root/" "$runner:$remote/" || return $?
    if [[ -n "${ALUMINOS_NETWORK_CODE:-}" ]]; then
        rsync -a --protect-args -- "$ALUMINOS_NETWORK_CODE" "$runner:$remote/network-firmware.fd" || return $?
    fi
    evidence="$root/target/remote-evidence/$runner/$(basename "$remote")"
    mkdir -p "$evidence" || return $?
    # Values interpolated below are all allowlisted above or validated remote paths.
    ssh -o BatchMode=yes "$runner" bash -s -- "$remote" "$action" "$arch" "$timeout" "$image_case" "$browser_candidate" <<'REMOTE' 2>&1 | tee "$evidence/session.log" || status=$?
set -euo pipefail
cd "$1"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=4
if [[ -n "${6:-}" ]]; then export ALUMINOS_ARM_BROWSER_CANDIDATE="$6"; else unset ALUMINOS_ARM_BROWSER_CANDIDATE; fi
if [[ -f "$PWD/network-firmware.fd" ]]; then export ALUMINOS_NETWORK_CODE="$PWD/network-firmware.fd"; fi
# Installation is intentionally explicit, not performed by the harness.
cargo +nightly-2026-10-26 --version
case_args=()
if [[ -n "${5:-}" ]]; then case_args=(--case "$5"); fi
cargo +nightly-2026-10-26 xtask "$2" --target "$3" --timeout "$4" "${case_args[@]}"
REMOTE
    rsync -a --exclude=VARS.fd --exclude=build/ --exclude=source/ "$runner:$remote/target/xtask/logs/" "$evidence/logs/" 2>/dev/null || true
    echo "Evidence: $evidence (remote tree retained: $remote)"
    return "$status"
}
status=0
if [[ "$target" == all ]]; then
    run_one aarch64 || status=1
    run_one x86_64 || status=1
else
    run_one "$target" || status=1
fi
exit "$status"
