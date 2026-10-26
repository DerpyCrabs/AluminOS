#!/usr/bin/env bash
# Fresh dedicated tree per invocation. Never rsync --delete or touch spark-1.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
action=${1:-test}
if (($#)); then shift; fi
target=all
timeout=120
image_case=
while (($#)); do
    case "$1" in
        --target) target=${2:?missing target}; shift 2 ;;
        --case) image_case=${2:?missing case}; shift 2 ;;
        --timeout) timeout=${2:?missing timeout}; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
case "$action" in build|test|host-test|arch-check) ;; *) echo 'Use build, test, host-test or arch-check' >&2; exit 2 ;; esac
case "$target" in aarch64|x86_64|all) ;; *) echo 'Invalid target' >&2; exit 2 ;; esac
case "$image_case" in ""|pass|fail|component-fatal|capacity|malformed-table|write-text|write-rodata|execute-data|retired-alias|display) ;; *) echo 'Invalid image case' >&2; exit 2 ;; esac
[[ "$timeout" =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid timeout' >&2; exit 2; }
run_one() {
    local arch=$1 runner remote status=0 evidence
    case "$arch" in aarch64) runner=spark-3 ;; x86_64) runner=spark-2 ;; esac
    remote=$(ssh -o BatchMode=yes "$runner" 'mkdir -p "$HOME/Projects/AluminOS-runs"; mktemp -d "$HOME/Projects/AluminOS-runs/run.XXXXXXXX"') || return $?
    [[ "$remote" =~ ^/home/crab/Projects/AluminOS-runs/run\.[a-zA-Z0-9]+$ ]] || { echo 'Unexpected remote directory' >&2; return 1; }
    echo "Runner: $runner; checkout: $remote"
    rsync -a --exclude=/.git --exclude=/target --exclude=/.venv --exclude=/__pycache__ --exclude='*.pyc' "$root/" "$runner:$remote/" || return $?
    evidence="$root/target/remote-evidence/$runner/$(basename "$remote")"
    mkdir -p "$evidence" || return $?
    # Values interpolated below are all allowlisted above or validated remote paths.
    ssh -o BatchMode=yes "$runner" bash -s -- "$remote" "$action" "$arch" "$timeout" "$image_case" <<'REMOTE' 2>&1 | tee "$evidence/session.log" || status=$?
set -euo pipefail
cd "$1"
export PATH="$HOME/.cargo/bin:$PATH"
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
