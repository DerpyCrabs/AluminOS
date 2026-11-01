#!/usr/bin/env bash
# Fresh dedicated tree per invocation; this wrapper uses the configured build runners.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
action=${1:-test}
if (($#)); then shift; fi
target=all
timeout=120
image_case=
qemu_pinning=
browser_candidate=${ALUMINOS_ARM_BROWSER_CANDIDATE:-}
runner_override=
x86_smp_negative=${ALUMINOS_X86_SMP_NEGATIVE:-0}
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
        --pinning) qemu_pinning=${2:?missing cpu[,cpu...]:io}; shift 2 ;;
        --browser-candidate) browser_candidate=${2:?missing id@sha256}; shift 2 ;;
        --runner) runner_override=${2:?missing runner}; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
case "$action" in demo|build|run|test|host-test|arch-check) ;; *) echo 'Use demo, build, run, test, host-test or arch-check' >&2; exit 2 ;; esac
case "$target" in aarch64|x86_64|all) ;; *) echo 'Invalid target' >&2; exit 2 ;; esac
if [[ -n "$runner_override" ]]; then
    if [[ "$target" == aarch64 && "$runner_override" =~ ^spark-[123]$ ]]; then :
    elif [[ "$target" == x86_64 && "$runner_override" == mind ]]; then :
    else echo 'ARM runners are spark-1/2/3; x86 execution uses mind' >&2; exit 2
    fi
fi
case "$image_case" in ""|smp|smp-topology|smp-runtime|smp-deadlines|smp-memory|smp-scheduler|smp-personality|smp-host|smp-foreign|smp-http-stress|smp-browser-owner|smp-browser-shared|pass|fail|component-fatal|capacity|malformed-table|write-text|write-rodata|execute-data|retired-alias|display|primary-idle|input|threads|text|network|cxx|browser|browser-smp|browser-google|browser-speedometer|browser-google-smp-single|browser-google-smp|browser-speedometer-smp|browser-speedometer-smp-single|mapping-benchmark|memory-compare|owner-ledger|audio|browser-audio|browser-scanout|browser-gpu|browser-gpu-smp|browser-desktop-media|block|block-ro|block-short-used|block-bad-used-id|block-timeout) ;; *) echo 'Invalid image case' >&2; exit 2 ;; esac
case "$image_case:$target" in primary-idle:aarch64|audio:aarch64|browser-audio:aarch64|browser-scanout:aarch64|browser-gpu:aarch64|browser-gpu-smp:aarch64|browser-desktop-media:aarch64|browser-desktop-media:x86_64|block:aarch64|block-ro:aarch64|block-short-used:aarch64|block-bad-used-id:aarch64|block-timeout:aarch64) ;;
    primary-idle:*|audio:*|browser-audio:*|browser-scanout:*|browser-gpu:*|browser-gpu-smp:*|browser-desktop-media:*|block:*|block-ro:*|block-short-used:*|block-bad-used-id:*|block-timeout:*) echo 'GPU/audio/block profiles require explicit aarch64' >&2; exit 2 ;;
esac
[[ "$timeout" =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid timeout' >&2; exit 2; }
if [[ -n "$qemu_pinning" && ! "$qemu_pinning" =~ ^[0-9]+(,[0-9]+)*:[0-9]+$ ]]; then echo "Invalid pinning" >&2; exit 2; fi
if [[ -n "$browser_candidate" ]]; then
    [[ "$browser_candidate" =~ ^[a-zA-Z0-9_-]+@[0-9a-f]{64}$ && "$target" == aarch64 ]] || { echo 'Candidate requires aarch64 and id@sha256' >&2; exit 2; }
    case "$action:$image_case" in build:browser*|run:browser*|test:browser*|build:mapping-benchmark|run:mapping-benchmark|test:mapping-benchmark|build:memory-compare|run:memory-compare|test:memory-compare|build:owner-ledger|run:owner-ledger|test:owner-ledger|build:smp-foreign|run:smp-foreign|test:smp-foreign|build:smp-http-stress|run:smp-http-stress|test:smp-http-stress|build:smp-browser-owner|run:smp-browser-owner|test:smp-browser-owner|build:smp-browser-shared|run:smp-browser-shared|test:smp-browser-shared) ;; *) echo 'Candidate requires a browser image build/run/test' >&2; exit 2;; esac
fi
if [[ "$image_case" == browser-smp && "$target" != x86_64 ]]; then echo 'preserved SMP browser requires x86_64' >&2;exit 2;fi
if [[ "$action" == demo && ( "$target" != x86_64 || "$image_case" != browser ) ]]; then
    echo 'demo requires x86_64 and the complete browser image' >&2; exit 2
fi
if [[ ( "$image_case" == browser-google || "$image_case" == browser-speedometer || "$image_case" == mapping-benchmark || "$image_case" == memory-compare || "$image_case" == owner-ledger ) && "$target" != aarch64 ]]; then
    echo "$image_case requires explicit --target aarch64" >&2; exit 2
fi
if [[ ( "$image_case" == smp || "$image_case" == smp-topology || "$image_case" == smp-runtime || "$image_case" == smp-deadlines || "$image_case" == smp-memory || "$image_case" == smp-scheduler || "$image_case" == smp-personality || "$image_case" == smp-host || "$image_case" == smp-foreign || "$image_case" == smp-http-stress || "$image_case" == smp-browser-owner || "$image_case" == smp-browser-shared || "$image_case" == browser-google-smp-single || "$image_case" == browser-google-smp || "$image_case" == browser-speedometer-smp || "$image_case" == browser-speedometer-smp-single ) && "$target" != aarch64 && !( "$target" == x86_64 && ( "$image_case" == smp || "$image_case" == smp-memory || "$image_case" == smp-scheduler || "$image_case" == smp-runtime ) ) ]]; then
    echo 'SMP requires one supported explicit architecture/profile' >&2; exit 2
fi
if [[ "$image_case" == cxx && "$target" != x86_64 ]]; then
    echo "$image_case requires explicit --target x86_64" >&2; exit 2
fi
if [[ "$action" == run && ( "$target" == all || -z "$image_case" ) ]]; then
    echo 'run requires one explicit --target and --case; skips host suites' >&2; exit 2
fi
if [[ "$x86_smp_negative" != 0 && !( "$x86_smp_negative" == 1 && "$target" == x86_64 && "$image_case" == smp-memory ) ]]; then
    echo 'Negative shootdown requires explicit x86 smp-memory'; exit 2
fi
run_one() {
    local arch=$1 runner remote status=0 evidence jobs=4
    case "$arch" in
        aarch64) runner=spark-3 ;;
        x86_64)
            # The authenticated cross-compiler SDK is ARM-hosted. Only a
            # build may use it; x86 tests and guests execute on mind.
            if [[ "$action" == build ]]; then runner=spark-2; else runner=mind; fi ;;
    esac
    if [[ -n "$runner_override" ]]; then runner=$runner_override; fi
    if [[ "$runner" == spark-1 ]]; then jobs=2; fi
    remote=$(ssh -o BatchMode=yes "$runner" 'mkdir -p "$HOME/Projects/AluminOS-runs"; mktemp -d "$HOME/Projects/AluminOS-runs/run.XXXXXXXX"') || return $?
    [[ "$remote" =~ ^/home/crab/Projects/AluminOS-runs/run\.[a-zA-Z0-9]+$ ]] || { echo 'Unexpected remote directory' >&2; return 1; }
    echo "Runner: $runner; checkout: $remote"
    rsync -a --exclude=/.git --exclude=target/ --exclude=/artifacts/ --exclude=/.cache/ --exclude=/.venv --exclude=/__pycache__ --exclude='*.pyc' --exclude=/tests/virtio-gpu/evidence "$root/" "$runner:$remote/" || return $?
    if [[ -n "${ALUMINOS_NETWORK_CODE:-}" ]]; then
        rsync -a --protect-args -- "$ALUMINOS_NETWORK_CODE" "$runner:$remote/network-firmware.fd" || return $?
    fi
    evidence="$root/target/remote-evidence/$runner/$(basename "$remote")"
    mkdir -p "$evidence" || return $?
    # SSH joins command arguments into a remote shell string. Quote every slot,
    # including empty optional fields, so pinning cannot shift into candidate.
    local remote_command name argument
    printf -v remote_command 'bash -s -- %q %q %q %q %q %q %q %q %q' "$remote" "$action" "$arch" "$timeout" "$image_case" "$browser_candidate" "$qemu_pinning" "$x86_smp_negative" "$jobs"
    # These are explicit runner-local paths/settings. Forward values literally;
    # the selected image's existing validators own admission and pin checking.
    for name in ALUMINOS_LOCAL_DESKTOP ALUMINOS_X86_BROWSER_CANDIDATE ALUMINOS_X86_TRIAL_STORE ALUMINOS_LIMINE_ARCHIVE ALUMINOS_ARM_TRIAL_STORE ALUMINOS_DERP_ORIGIN ALUMINOS_DERP_ROOT ALUMINOS_SHELL ALUMINOS_SHELL_INPUT ALUMINOS_SHELL_COMPILE_COMMANDS ALUMINOS_SHELL_ASSETS ALUMINOS_AUDIO_QEMU ALUMINOS_AUDIO_SLIRP ALUMINOS_AUDIO_PLATFORM ALUMINOS_AUDIO_BROWSER_MEMORY ALUMINOS_AUDIO_CODEC ALUMINOS_AUDIO_CONTROL_TEST ALUMINOS_AUDIO_NEGATIVE ALUMINOS_AUDIO_LIFECYCLE ALUMINOS_AUDIO_TEARDOWN ALUMINOS_INPUT_LATENCY ALUMINOS_PAGE_LOAD ALUMINOS_DEADLINE_TRACE ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS ALUMINOS_NATIVE_IDLE_POLICY; do
        if [[ -v "$name" ]]; then
            printf -v argument ' %q' "$name=${!name}"
            remote_command+=$argument
        fi
    done
    ssh -o BatchMode=yes "$runner" "$remote_command" <<'REMOTE' 2>&1 | tee "$evidence/session.log" || status=$?
set -euo pipefail
cd "$1"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${9:-4}
for setting in "${@:10}"; do export "$setting"; done
if [[ "${8:-0}" == 1 ]]; then export ALUMINOS_X86_SMP_NEGATIVE=1; else unset ALUMINOS_X86_SMP_NEGATIVE; fi
if [[ -n "${7:-}" ]]; then export ALUMINOS_QEMU_PINNING="$7"; else unset ALUMINOS_QEMU_PINNING; fi
if [[ -n "${6:-}" ]]; then export ALUMINOS_ARM_BROWSER_CANDIDATE="$6"; else unset ALUMINOS_ARM_BROWSER_CANDIDATE; fi
if [[ -f "$PWD/network-firmware.fd" ]]; then export ALUMINOS_NETWORK_CODE="$PWD/network-firmware.fd"; fi
# Installation is intentionally explicit, not performed by the harness.
cargo_command=(cargo +nightly-2026-10-26)
if [[ "$3" == x86_64 && ( "$2" != build || "$(hostname)" == lunarempire ) ]]; then
    [[ "$(uname -m)" == x86_64 && "$(hostname)" == lunarempire ]] || { echo 'x86 execution requires mind' >&2; exit 2; }
    toolchain="$HOME/Projects/AluminOS-mind/target/rust-nightly-2026-10-26"
    [[ -x "$toolchain/bin/cargo" && -x "$toolchain/bin/rustc" ]] || { echo 'Mind private toolchain is missing' >&2; exit 2; }
    export PATH="$toolchain/bin:$PATH" RUSTC="$toolchain/bin/rustc" RUSTDOC="$toolchain/bin/rustdoc"
    export CARGO_HOME="$HOME/Projects/AluminOS-mind/target/cargo-home"
    unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS LD_PRELOAD LD_AUDIT LD_LIBRARY_PATH
    cargo_command=("$toolchain/bin/cargo")
fi
"${cargo_command[@]}" --version
case_args=()
if [[ -n "${5:-}" ]]; then case_args=(--case "$5"); fi
"${cargo_command[@]}" xtask "$2" --target "$3" --timeout "$4" "${case_args[@]}"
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
