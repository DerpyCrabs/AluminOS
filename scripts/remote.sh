#!/usr/bin/env bash
# Incremental source sync and Cargo builds in one persistent tree per runner.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
action=${1:-test}
if (($#)); then shift; fi
target=all
timeout=120
image_case=
machine=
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
        --machine) machine=${2:?missing machine}; shift 2 ;;
        --target) target=${2:?missing target}; shift 2 ;;
        --case) image_case=${2:?missing case}; shift 2 ;;
        --timeout) timeout=${2:?missing timeout}; shift 2 ;;
        --pinning) qemu_pinning=${2:?missing cpu[,cpu...]:io}; shift 2 ;;
        --browser-candidate) browser_candidate=${2:?missing id@sha256}; shift 2 ;;
        --runner) runner_override=${2:?missing runner}; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
# Refuse image variants before SSH/source sync. Only Mind has a migrated
# machine closure. VFIO workloads continue to consume an authenticated ESP.
if [[ "$action" == build ]]; then
    [[ "$machine" == mind && -z "$image_case" && "$target" == all ]] || { echo 'build requires --machine mind without --case/--target' >&2; exit 2; }
    target=x86_64
    image_case=browser-nvidia # fixed resource/launch ABI, not workload selection
elif [[ -n "$machine" ]]; then
    echo '--machine is currently supported only for build' >&2; exit 2
elif [[ "$action" == demo || "$action" == test || ( "$action" == run && "$image_case" != browser-nvidia && "$image_case" != vkquake ) ]]; then
    echo 'case-built images removed; runtime diagnostic migration required' >&2; exit 2
fi
# Shared with xtask admission: these x86 CPU profiles require Spark's pinned
# TCG installation. GPU/VFIO execution remains on Mind.
cpu_profile=false
while IFS= read -r profile; do
    if [[ "$image_case" == "$profile" ]]; then cpu_profile=true; fi
done < "$root/xtask/cpu-profiles.txt"
case "$action" in quake-linux|quake-linux-build|quake-build|engine-build|git-build|ext4-check|fs-bench|vfio|vfio-setup|demo|build|run|test|host-test|arch-check) ;; *) echo 'Use quake-build, engine-build, git-build, ext4-check, fs-bench, demo, build, run, test, host-test, arch-check, vfio or vfio-setup' >&2; exit 2 ;; esac
if [[ ( "$action" == quake-linux-build || "$action" == quake-linux ) && ( "$target" != x86_64 || -n "$image_case" || ( -n "$runner_override" && "$runner_override" != mind ) ) ]]; then
    echo 'quake-linux-build requires --target x86_64 on mind, without --case' >&2; exit 2
fi
if [[ "$action" == ext4-check && ( "$target" != aarch64 || -n "$image_case" ) ]]; then
    echo 'ext4-check requires --target aarch64 without --case' >&2; exit 2
fi
if [[ "$action" == fs-bench && ( "$target" != aarch64 || -n "$image_case" || ( -n "$runner_override" && "$runner_override" != spark-3 ) ) ]]; then
    echo 'fs-bench requires --target aarch64 on spark-3, without --case' >&2; exit 2
fi
if [[ ( "$action" == vfio || "$action" == vfio-setup ) && ( "$target" != x86_64 || -n "$image_case" ) ]]; then
    echo 'vfio requires --target x86_64, no --case, and --timeout <= 300 (seconds per cycle)' >&2; exit 2
fi
if [[ ( "$action" == quake-build || "$action" == git-build || "$action" == engine-build ) && ( "$target" != x86_64 || ( -n "$image_case" && !( "$action" == engine-build && ( "$image_case" == profile-ext4 || "$image_case" == browser-ext4 || "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia ) ) ) || ( -n "$runner_override" && "$runner_override" != spark-2 ) ) ]]; then
    echo "$action requires --target x86_64 without --case, using spark-2" >&2; exit 2
fi
case "$target" in aarch64|x86_64|all) ;; *) echo 'Invalid target' >&2; exit 2 ;; esac
if [[ -v ALUMINOS_BROWSER_FIXTURE ]]; then
    echo "ALUMINOS_BROWSER_FIXTURE removed; use the runtime initial URL" >&2; exit 2
fi
# Browser builds have one engine closure. Frozen VFIO runs consume their ESP.
if [[ -n "$browser_candidate" ]]; then
    echo 'Retired browser candidates are unsupported; use ALUMINOS_CURRENT_ENGINE' >&2; exit 2
fi
for name in ALUMINOS_X86_CXX_ENTRY_ROOT ALUMINOS_X86_CXX_BRIDGE_OBJECT ALUMINOS_X86_BROWSER_CANDIDATE ALUMINOS_X86_TRIAL_STORE ALUMINOS_ARM_TRIAL_STORE; do
    if [[ -v "$name" ]]; then echo "Retired browser selector: $name; use ALUMINOS_CURRENT_ENGINE" >&2; exit 2; fi
done
if [[ "$action" == build || "$action" == run || "$action" == test || "$action" == demo ]]; then
    case "$image_case" in
        browser*|mapping-benchmark|memory-compare|owner-ledger|smp-foreign|smp-http-stress|smp-browser-owner)
            if [[ "$action:$image_case" != run:browser-nvidia && -z ${ALUMINOS_CURRENT_ENGINE:-} ]]; then
                echo 'Browser build requires ALUMINOS_CURRENT_ENGINE=manifest@sha256; the January engine is removed' >&2; exit 2
            fi ;;
    esac
fi
case "${ALUMINOS_MESA_BUILD:-0}" in 0|1) ;; *) echo 'ALUMINOS_MESA_BUILD must be 0 or 1' >&2; exit 2 ;; esac
if [[ -n "$runner_override" ]]; then
    if [[ "$target" == aarch64 && "$runner_override" =~ ^spark-[123]$ ]]; then :
    elif [[ "$target" == x86_64 && "$runner_override" == spark-2 && ( "$action" == quake-build || "$action" == git-build || "$action" == engine-build || "$action" == build ) ]]; then :
    elif [[ "$target" == x86_64 && "$runner_override" == mind ]]; then :
    elif [[ "$target" == x86_64 && "$runner_override" == spark-2 && "$cpu_profile" == true && "$action" == run ]]; then :
    else echo 'ARM runners are spark-1/2/3; x86 execution uses mind' >&2; exit 2
    fi
fi
case "$image_case" in ""|vkquake|nvidia|nvidia-retained|mesa-nvidia|browser-nvidia|smp|smp-topology|smp-runtime|smp-deadlines|smp-memory|smp-scheduler|smp-personality|smp-host|smp-foreign|smp-http-stress|smp-browser-owner|pass|fail|component-fatal|capacity|malformed-table|memory-post|write-text|write-rodata|execute-data|retired-alias|display|primary-idle|input|threads|text|network|cxx|cxx-ext4|profile-ext4|browser-ext4|git-ext4|browser|browser-smp|browser-google|browser-speedometer|browser-google-smp|browser-speedometer-smp|mapping-benchmark|memory-compare|owner-ledger|audio|browser-audio|browser-scanout|browser-gpu|browser-gpu-smp|browser-desktop-media|ext4-namespace|ext4-read|ext4-replay|block|block-ro|block-short-used|block-bad-used-id|block-timeout) ;; *) echo 'Invalid image case' >&2; exit 2 ;; esac
if [[ ( "$image_case" == nvidia || "$image_case" == nvidia-retained || "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia || "$image_case" == vkquake ) && ( "$target" != x86_64 || ( "$action" != build && "$action" != run && "$action" != host-test && !( "$action" == engine-build && ( "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia ) ) ) ) ]]; then
    echo 'nvidia requires explicit x86_64 build, run or host-test' >&2; exit 2
fi
if [[ "$image_case" == browser-nvidia && "$action" == build && -z ${ALUMINOS_SHELL_ASSETS:-} ]]; then
    echo 'browser-nvidia build requires ALUMINOS_SHELL_ASSETS pointing to the built shell dist on the runner' >&2; exit 2
fi
if [[ ( "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia || "$image_case" == vkquake ) && "$action" == run && -z ${ALUMINOS_VFIO_ESP:-} ]]; then
    echo 'browser-nvidia/mesa-nvidia run requires ALUMINOS_VFIO_ESP from the authenticated cross-build' >&2; exit 2
fi
# These run profiles consume a frozen ESP; selecting a package here cannot
# update it. Reject the ambiguous request before any SSH or source sync.
if [[ "$action" == run && ( "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia || "$image_case" == vkquake ) && -n ${ALUMINOS_CURRENT_ENGINE:-} ]]; then
    echo 'VFIO run uses ALUMINOS_VFIO_ESP unchanged; ALUMINOS_CURRENT_ENGINE is a build input. Build with that manifest, transfer the resulting FAT, then run with only ALUMINOS_VFIO_ESP.' >&2; exit 2
fi
case "$image_case:$target" in
    primary-idle:aarch64|browser-scanout:aarch64|browser-gpu-smp:aarch64) ;;
    primary-idle:*|browser-scanout:*|browser-gpu-smp:*) echo 'Selected profile requires aarch64' >&2; exit 2 ;;
    audio:all|browser-audio:all|browser-gpu:all|browser-desktop-media:all|block:all|block-ro:all|block-short-used:all|block-bad-used-id:all|block-timeout:all) echo 'Selected profile requires one explicit architecture' >&2; exit 2 ;;
esac
[[ "$timeout" =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid timeout' >&2; exit 2; }
if [[ ( "$action" == vfio || "$action" == vfio-setup || ( "$action" == run && ( "$image_case" == nvidia || "$image_case" == nvidia-retained || "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia || "$image_case" == vkquake ) ) ) && ( ${#timeout} -gt 3 || "$timeout" -gt 300 ) ]]; then
    echo 'VFIO timeout must be 1..300 seconds per cycle' >&2; exit 2
fi
if [[ -n ${ALUMINOS_VFIO_CYCLES:-} ]]; then
    if [[ "$action" != run || ( "$image_case" != browser-nvidia && "$image_case" != mesa-nvidia ) || ! "$ALUMINOS_VFIO_CYCLES" =~ ^[12]$ ]]; then
        echo 'ALUMINOS_VFIO_CYCLES requires browser-nvidia or mesa-nvidia run and 1 or 2' >&2; exit 2
    fi
    if [[ ${ALUMINOS_VFIO_BROWSER_OBSERVE:-0} == 1 && "$ALUMINOS_VFIO_CYCLES" != 1 ]]; then
        echo 'Browser observation requires one cycle' >&2; exit 2
    fi
fi
if [[ "$action" == run && "$image_case" == browser-nvidia && -n ${ALUMINOS_VFIO_DRAG_SECONDS:-} ]]; then
    drag_seconds=$ALUMINOS_VFIO_DRAG_SECONDS
    if [[ ! "$drag_seconds" =~ ^[1-9][0-9]*$ || ${#drag_seconds} -gt 3 ]] || (( drag_seconds >= timeout )); then
        echo 'VFIO drag-seconds must be positive and less than --timeout' >&2; exit 2
    fi
fi
if [[ -n "$qemu_pinning" && ! "$qemu_pinning" =~ ^[0-9]+(,[0-9]+)*:[0-9]+$ ]]; then echo "Invalid pinning" >&2; exit 2; fi

if [[ "$image_case" == browser-smp && "$target" != x86_64 ]]; then echo 'preserved SMP browser requires x86_64' >&2;exit 2;fi
if [[ "$action" == demo && ( "$target" != x86_64 || "$image_case" != browser ) ]]; then
    echo 'demo requires x86_64 and the complete browser image' >&2; exit 2
fi
if [[ ( "$image_case" == browser-google || "$image_case" == browser-speedometer || "$image_case" == mapping-benchmark || "$image_case" == memory-compare || "$image_case" == owner-ledger ) && "$target" != aarch64 && !( "$image_case" == browser-google && "$target" == x86_64 && -n ${ALUMINOS_CURRENT_ENGINE:-} ) ]]; then
    echo "$image_case requires explicit --target aarch64" >&2; exit 2
fi
if [[ ( "$image_case" == smp || "$image_case" == smp-topology || "$image_case" == smp-runtime || "$image_case" == smp-deadlines || "$image_case" == smp-memory || "$image_case" == smp-scheduler || "$image_case" == smp-personality || "$image_case" == smp-host || "$image_case" == smp-foreign || "$image_case" == smp-http-stress || "$image_case" == smp-browser-owner || "$image_case" == browser-google-smp || "$image_case" == browser-speedometer-smp ) && "$target" != aarch64 && !( "$target" == x86_64 && ( "$image_case" == smp || "$image_case" == smp-memory || "$image_case" == smp-scheduler || "$image_case" == smp-runtime ) ) ]]; then
    echo 'SMP requires one supported explicit architecture/profile' >&2; exit 2
fi
if [[ ( "$image_case" == cxx || "$image_case" == cxx-ext4 || "$image_case" == profile-ext4 || "$image_case" == git-ext4 ) && "$target" != x86_64 ]]; then
    echo "$image_case requires explicit --target x86_64" >&2; exit 2
fi
if [[ "$action" == run && ( "$target" == all || -z "$image_case" ) ]]; then
    echo 'run requires one explicit --target and --case; skips host suites' >&2; exit 2
fi
if [[ "$x86_smp_negative" != 0 && !( "$x86_smp_negative" == 1 && "$target" == x86_64 && "$image_case" == smp-memory ) ]]; then
    echo 'Negative shootdown requires explicit x86 smp-memory'; exit 2
fi
run_one() (
    local arch=$1 runner remote status=0 evidence jobs=4
    local ssh_options=(-o BatchMode=yes -o ControlMaster=auto -o ControlPersist=60 -o "ControlPath=$HOME/.ssh/aluminos-%C")
    export RSYNC_RSH="ssh -o BatchMode=yes -o ControlMaster=auto -o ControlPersist=60 -o ControlPath=$HOME/.ssh/aluminos-%C"
    case "$arch" in
        aarch64) runner=spark-3 ;;
        x86_64)
            # Cross builds and catalogued CPU runs use Spark's pinned SDK/TCG.
            # Device/VFIO execution and x86 host checks use Mind.
            if [[ "$action" == build || "$action" == quake-build || "$action" == git-build || "$action" == engine-build || ( "$action" == run && "$cpu_profile" == true ) ]]; then runner=spark-2; else runner=mind; fi ;;
    esac
    if [[ -n "$runner_override" ]]; then runner=$runner_override; fi
    if [[ "$runner" == spark-1 ]]; then jobs=2; fi
    mkdir -p "$root/target/remote-evidence/$runner" || return $?
    evidence=$(mktemp -d "$root/target/remote-evidence/$runner/run.XXXXXXXX") || return $?
    local span_clock="$root/scripts/runner-spans.py" span_start span_result
    span_now() { python3 "$span_clock" now; }
    span_record() { python3 "$span_clock" record "$evidence/spans.jsonl" "$1" "$2" "$3" || :; }
    span_run() {
        local stage=$1 started result=0
        shift
        started=$(span_now)
        "$@" || result=$?
        span_record "$stage" "$started" "$result"
        return "$result"
    }
    # EXIT runs for early discovery/sync failures too; never replace their status.
    trap 'span_result=$?; printf "%s\n" "$span_result" > "$evidence/exit-status"' EXIT
    mkdir -p "$root/target/remote-locks" || return $?
    local lock_fd
    exec {lock_fd}>"$root/target/remote-locks/$runner.lock"
    span_run local_lock_wait flock "$lock_fd" || return $?
    remote=$(span_run ssh_discovery ssh "${ssh_options[@]}" "$runner" 'mkdir -p "$HOME/Projects/AluminOS-build"; realpath "$HOME/Projects/AluminOS-build"') || return $?
    [[ "$remote" == /home/crab/Projects/AluminOS-build ]] || { echo 'Unexpected remote directory' >&2; return 1; }
    echo "Runner: $runner; checkout: $remote"
    span_run source_rsync rsync -a --delete --stats --exclude=/.git --exclude=target/ --exclude=/artifacts/ --exclude=/.cache/ --exclude=/.venv --exclude=/__pycache__ --exclude='*.pyc' --exclude=/tests/virtio-gpu/evidence "$root/" "$runner:$remote/" || return $?
    if [[ -n "${ALUMINOS_NETWORK_CODE:-}" ]]; then
        span_run firmware_rsync rsync -a --protect-args -- "$ALUMINOS_NETWORK_CODE" "$runner:$remote/network-firmware.fd" || return $?
    fi
    # SSH joins command arguments into a remote shell string. Quote every slot,
    # including empty optional fields, so pinning cannot shift into candidate.
    local remote_command name argument
    printf -v remote_command 'bash -s -- %q %q %q %q %q %q %q %q %q' "$remote" "$action" "$arch" "$timeout" "$image_case" "$browser_candidate" "$qemu_pinning" "$x86_smp_negative" "$jobs"
    # These are explicit runner-local paths/settings. Forward values literally;
    # the selected image's existing validators own admission and pin checking.
    for name in ALUMINOS_EXT4_READ_DIAGNOSTIC ALUMINOS_VKQUAKE_OBSERVE ALUMINOS_VKQUAKE_LINUX_COMPRESSION ALUMINOS_VKQUAKE_GPU_TIMING ALUMINOS_VKQUAKE_VSYNC ALUMINOS_VKQUAKE_ASSETS ALUMINOS_FS_BENCH_RESUME ALUMINOS_VFIO_OBSERVATION_VIDEO ALUMINOS_VFIO_CYCLES ALUMINOS_VFIO_VIDEO_STABILITY ALUMINOS_CURRENT_ENGINE ALUMINOS_DISPLAY_MODES ALUMINOS_BROWSER_FIXTURE ALUMINOS_SKIA_BUILD ALUMINOS_NAK_PROBE ALUMINOS_MESA_BUILD ALUMINOS_MESA_STOP ALUMINOS_MESA_STOP_MS ALUMINOS_VFIO_BROWSER_ANIMATION ALUMINOS_VFIO_BROWSER_PROFILE ALUMINOS_VFIO_BROWSER_SCROLL ALUMINOS_VFIO_BROWSER_VIDEO ALUMINOS_VFIO_BROWSER_WINDOWS ALUMINOS_VFIO_BROWSER_OBSERVE ALUMINOS_VFIO_DRAG_SECONDS ALUMINOS_VFIO_ESP CLANG LLVM_AR ALUMINOS_LOCAL_DESKTOP ALUMINOS_X86_BROWSER_CANDIDATE ALUMINOS_X86_TRIAL_STORE ALUMINOS_LIMINE_ARCHIVE ALUMINOS_ARM_TRIAL_STORE ALUMINOS_DERP_ORIGIN ALUMINOS_DERP_ROOT ALUMINOS_SHELL ALUMINOS_SHELL_INPUT ALUMINOS_SHELL_COMPILE_COMMANDS ALUMINOS_SHELL_ASSETS ALUMINOS_AUDIO_QEMU ALUMINOS_AUDIO_SLIRP ALUMINOS_AUDIO_PLATFORM ALUMINOS_AUDIO_BROWSER_MEMORY ALUMINOS_AUDIO_CODEC ALUMINOS_AUDIO_CONTROL_TEST ALUMINOS_AUDIO_NEGATIVE ALUMINOS_AUDIO_LIFECYCLE ALUMINOS_AUDIO_TEARDOWN ALUMINOS_INPUT_LATENCY ALUMINOS_PAGE_LOAD ALUMINOS_DEADLINE_TRACE ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS ALUMINOS_NATIVE_IDLE_POLICY; do
        if [[ -v "$name" ]]; then
            printf -v argument ' %q' "$name=${!name}"
            remote_command+=$argument
        fi
    done
    span_start=$(span_now)
    ssh "${ssh_options[@]}" "$runner" "$remote_command" <<'REMOTE' 2>&1 | tee "$evidence/session.log" || status=$?
set -euo pipefail
cd "$1"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${9:-4}
for setting in "${@:10}"; do export "$setting"; done
if [[ "${8:-0}" == 1 ]]; then export ALUMINOS_X86_SMP_NEGATIVE=1; else unset ALUMINOS_X86_SMP_NEGATIVE; fi
if [[ -n "${7:-}" ]]; then export ALUMINOS_QEMU_PINNING="$7"; else unset ALUMINOS_QEMU_PINNING; fi
if [[ -n "${6:-}" ]]; then export ALUMINOS_ARM_BROWSER_CANDIDATE="$6"; else unset ALUMINOS_ARM_BROWSER_CANDIDATE; fi
if [[ -f "$PWD/network-firmware.fd" ]]; then export ALUMINOS_NETWORK_CODE="$PWD/network-firmware.fd"; fi
vfio_pinning=()
if [[ -n "${7:-}" ]]; then vfio_pinning=(--pinning "$7"); fi
if [[ "$2" == engine-build ]]; then
    engine_args=()
    if [[ "${5:-}" == mesa-nvidia ]]; then engine_args+=(--loop); fi
    if [[ "${5:-}" == profile-ext4 ]]; then engine_args+=(--storage); fi
    if [[ "${5:-}" == browser-ext4 ]]; then engine_args+=(--cpu-browser); fi
    if [[ "${5:-}" == browser-nvidia ]]; then engine_args+=(--desktop); fi
    exec python3 toolchains/cxx/current/rebuild-engine.py "${engine_args[@]}"
fi
if [[ "$2" == quake-linux ]]; then
    [[ -n ${ALUMINOS_VFIO_ESP:-} ]] || { echo 'Linux comparison requires the paired AluminOS ESP launch contract'; exit 2; }
    python3 toolchains/vkquake/linux_root.py
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='vkQuake Linux comparison' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" --esp "$ALUMINOS_VFIO_ESP" --linux-game target/vkquake-linux/image.json
fi
if [[ "$2" == quake-linux-build ]]; then
    exec python3 toolchains/vkquake/linux.py
fi
if [[ "$2" == quake-build ]]; then
    exec python3 toolchains/vkquake/build.py
fi
if [[ "$2" == git-build ]]; then
    exec python3 toolchains/git/build.py
fi
if [[ "$2" == ext4-check ]]; then
    exec python3 toolchains/ext4/check.py
fi
if [[ "$2" == fs-bench ]]; then
    exec python3 toolchains/fs-bench/run.py --timeout "$4"
fi
# Installation is intentionally explicit, not performed by the harness.
if [[ "$2" == vfio || "$2" == vfio-setup ]]; then
    vfio_args=()
    if [[ "$2" == vfio-setup ]]; then vfio_args+=(--reserve); fi
    if [[ -n ${ALUMINOS_VFIO_ESP:-} ]]; then vfio_args+=(--esp "$ALUMINOS_VFIO_ESP"); fi
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='AluminOS VFIO diagnostic' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" "${vfio_args[@]}"
fi
cargo_command=(cargo +nightly-2026-10-26)
export RUST_BACKTRACE=1
cpu_profile=false
while IFS= read -r profile; do
    if [[ "${5:-}" == "$profile" ]]; then cpu_profile=true; fi
done < xtask/cpu-profiles.txt
if [[ "$3" == x86_64 && ( "$2" != build || "$(hostname)" == lunarempire ) && !( "$2" == run && "$cpu_profile" == true && "$(hostname)" == spark-a862 ) ]]; then
    [[ "$(uname -m)" == x86_64 && "$(hostname)" == lunarempire ]] || { echo 'x86 execution requires mind' >&2; exit 2; }
    export CARGO_HOME="$HOME/Projects/AluminOS-mind/target/cargo-home"
    unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS LD_PRELOAD LD_AUDIT LD_LIBRARY_PATH
fi
"${cargo_command[@]}" --version
case_args=()
if [[ -n "${5:-}" ]]; then case_args=(--case "$5"); fi
read_diagnostic_args=()
case "${ALUMINOS_EXT4_READ_DIAGNOSTIC:-0}" in
    0) ;;
    1) [[ "$2" == run && ( "${5:-}" == vkquake || "${5:-}" == browser-nvidia ) ]] || { echo "Read diagnostic requires a system workload" >&2; exit 2; }; read_diagnostic_args=(--ext4-read-diagnostic) ;;
    *) echo "ALUMINOS_EXT4_READ_DIAGNOSTIC must be 0 or 1" >&2; exit 2 ;;
esac
if [[ "$2" == run && "${5:-}" == vkquake ]]; then
    [[ -n ${ALUMINOS_VFIO_ESP:-} && -n ${ALUMINOS_VKQUAKE_ASSETS:-} ]] || { echo 'vkquake requires built ESP and runner-local assets'; exit 2; }
    [[ -z ${ALUMINOS_CURRENT_ENGINE:-} ]] || { echo 'VFIO consumes the built ESP, not build selectors'; exit 2; }
    game_observe_args=()
    case "${ALUMINOS_VKQUAKE_OBSERVE:-0}" in 0) ;; 1) game_observe_args=(--game-observe) ;; *) echo 'ALUMINOS_VKQUAKE_OBSERVE must be 0 or 1' >&2; exit 2 ;; esac
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='AluminOS vkQuake' python3 scripts/vfio-gpu.py "${game_observe_args[@]}" "${read_diagnostic_args[@]}" --seconds "$4" "${vfio_pinning[@]}" --esp "$ALUMINOS_VFIO_ESP" --game-assets "$ALUMINOS_VKQUAKE_ASSETS" --game-vsync "${ALUMINOS_VKQUAKE_VSYNC:-1}" --game-gpu-timing "${ALUMINOS_VKQUAKE_GPU_TIMING:-0}"
fi
if [[ "$2" == run && "${5:-}" == mesa-nvidia ]]; then
    skia_args=()
    if [[ -n ${ALUMINOS_VFIO_CYCLES:-} ]]; then skia_args+=(--cycles "$ALUMINOS_VFIO_CYCLES"); fi
    case "${ALUMINOS_SKIA_BUILD:-0}" in
        0) ;; 1) skia_args+=(--require-skia);; *) echo 'Invalid Skia selector' >&2; exit 2;;
    esac
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='AluminOS native Mesa GPU owner' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" --esp "$ALUMINOS_VFIO_ESP" --native-mesa "${skia_args[@]}"
fi
if [[ "$2" == run && "${5:-}" == browser-nvidia ]]; then
    browser_args=("${read_diagnostic_args[@]}")
    if [[ -n ${ALUMINOS_VFIO_OBSERVATION_VIDEO:-} ]]; then browser_args+=(--observation-video "$ALUMINOS_VFIO_OBSERVATION_VIDEO"); fi
    if [[ -n ${ALUMINOS_VFIO_CYCLES:-} ]]; then browser_args+=(--cycles "$ALUMINOS_VFIO_CYCLES"); fi
    if [[ -n ${ALUMINOS_VFIO_VIDEO_STABILITY:-} ]]; then browser_args+=(--video-stability "$ALUMINOS_VFIO_VIDEO_STABILITY"); fi
    case "${ALUMINOS_VFIO_BROWSER_PROFILE:-0}" in
        0) ;; 1) browser_args+=(--browser-profile) ;; *) echo 'Invalid VFIO browser profile selector' >&2; exit 2 ;;
    esac
    case "${ALUMINOS_VFIO_BROWSER_VIDEO:-0}" in
        0) ;; 1) browser_args+=(--browser-video) ;; *) echo 'Invalid VFIO browser video selector' >&2; exit 2 ;;
    esac
    case "${ALUMINOS_VFIO_BROWSER_SCROLL:-0}" in
        0) ;; 1) browser_args+=(--browser-scroll) ;; *) echo 'Invalid VFIO browser scroll selector' >&2; exit 2 ;;
    esac
    case "${ALUMINOS_VFIO_BROWSER_ANIMATION:-0}" in
        0) ;; 1) browser_args+=(--browser-animation) ;; *) echo 'Invalid VFIO browser animation selector' >&2; exit 2 ;;
    esac
    case "${ALUMINOS_VFIO_BROWSER_WINDOWS:-0}" in
        0) ;; 1) browser_args+=(--browser-windows);; *) echo 'Invalid browser windows selector' >&2; exit 2;;
    esac
    case "${ALUMINOS_VFIO_BROWSER_OBSERVE:-0}" in
        0) ;; 1) browser_args+=(--browser-observe);; audio) browser_args+=(--browser-observe audio);; *) echo 'Invalid browser observation selector' >&2; exit 2;;
    esac
    if [[ -n ${ALUMINOS_VFIO_DRAG_SECONDS:-} ]]; then browser_args+=(--drag-seconds "$ALUMINOS_VFIO_DRAG_SECONDS"); fi
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='AluminOS A2000 browser startup' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" --esp "$ALUMINOS_VFIO_ESP" --browser "${browser_args[@]}"
fi
if [[ "$2" == build ]]; then
    exec "${cargo_command[@]}" xtask build --machine mind
fi
"${cargo_command[@]}" xtask "$2" --target "$3" --timeout "$4" "${case_args[@]}"
REMOTE
    span_record remote_execution "$span_start" "$status"
    span_start=$(span_now)
    local collection_status=0
    # Fetch only this invocation's results, never the accumulated run history.
    local invocation
    while IFS= read -r invocation; do
        [[ "$invocation" =~ ^run-[0-9]+-[0-9]+$ ]] || continue
        mkdir -p "$evidence/logs/$invocation"
        rsync -a --exclude=linux-root.raw --exclude=VARS.fd --exclude=CODE.fd --exclude=build/ --exclude=source --exclude=browser-inputs/ --exclude=cxx-inputs/ --exclude=desktop-media-inputs/ --exclude=browser-kernel.elf --exclude=cxx-kernel.elf --exclude=network-firmware.fd --exclude=audio-platform.o --exclude='qemu-system-*' --exclude=qemu-roms/ "$runner:$remote/target/xtask/logs/$invocation/" "$evidence/logs/$invocation/" || { status=1; collection_status=1; }
    done < <(sed -n "s|^Invocation: $remote/target/xtask/logs/||p" "$evidence/session.log")
    span_record artifact_collection "$span_start" "$collection_status"
    span_run report_generation python3 "$root/xtask/report.py" "$evidence" --runner "$runner" --remote "$remote" --exit-code "$status" || status=1
    echo "Evidence: $evidence (build tree: $remote)"
    exec {lock_fd}>&-
    return "$status"
)
status=0
if [[ "$target" == all ]]; then
    run_one aarch64 || status=1
    run_one x86_64 || status=1
else
    run_one "$target" || status=1
fi
exit "$status"
