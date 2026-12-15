#!/usr/bin/env bash
# Incremental source sync and Cargo builds in one persistent tree per runner.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
action=${1:-build}
if (($#)); then shift; fi
target=all
timeout=120
image_case=
machine=
qemu_pinning=
runner_override=
gpu_selection=
intel_host_only=false
usb_ethernet=
journal_peer=
stress_seed=
boot_media=
host_test_filter=
if [[ "$action" == deploy-physical ]]; then
    ALUMINOS_DEPLOY_EXT4=
    ALUMINOS_DEPLOY_ESP=
    ALUMINOS_DEPLOY_BOOTNEXT=
    ALUMINOS_DEPLOY_VERIFY_ONLY=0
    ALUMINOS_DEPLOY_REBOOT=0
    ALUMINOS_DEPLOY_WATCHDOG=1
    deploy_ext4_set=0
    deploy_esp_set=0
    deploy_bootnext_set=0
fi
while (($#)); do
    case "$1" in
        --ext4|--esp|--bootnext|--verify-only|--reboot|--no-watchdog)
            [[ "$action" == deploy-physical ]] || { echo "$1 requires deploy-physical" >&2; exit 2; } ;;
    esac
    case "$1" in
        --ext4) ALUMINOS_DEPLOY_EXT4=${2?missing ext4 path}; deploy_ext4_set=1; shift 2 ;;
        --esp) ALUMINOS_DEPLOY_ESP=${2:?missing ESP path}; deploy_esp_set=1; shift 2 ;;
        --bootnext)
            [[ ${2:-} =~ ^[[:xdigit:]]{4}$ ]] || { echo '--bootnext requires four hex digits' >&2; exit 2; }
            ALUMINOS_DEPLOY_BOOTNEXT=$2; deploy_bootnext_set=1; shift 2 ;;
        --verify-only) ALUMINOS_DEPLOY_VERIFY_ONLY=1; shift ;;
        --reboot) ALUMINOS_DEPLOY_REBOOT=1; shift ;;
        --no-watchdog) ALUMINOS_DEPLOY_WATCHDOG=0; shift ;;
        --filter) host_test_filter=${2:?missing host test pattern}; shift 2 ;;
        --boot-media) boot_media=${2:?missing USB media path}; shift 2 ;;
        --stress-seed) stress_seed=${2:?missing stress seed}; shift 2 ;;
        --journal-peer) journal_peer=${2:?missing collector address:port}; shift 2 ;;
        --host-only) intel_host_only=true; shift ;;
        --machine) machine=${2:?missing machine}; shift 2 ;;
        --usb-hub) usb_ethernet=hub; shift ;;
        --usb-ethernet)
            usb_ethernet=auto; shift
            if (($#)) && [[ "$1" != --* ]]; then usb_ethernet=$1; shift; fi ;;
        --gpu) gpu_selection=${2:?missing GPU selection}; shift 2 ;;
        --target) target=${2:?missing target}; shift 2 ;;
        --case) image_case=${2:?missing case}; shift 2 ;;
        --timeout) timeout=${2:?missing timeout}; shift 2 ;;
        --pinning) qemu_pinning=${2:?missing cpu[,cpu...]:io}; shift 2 ;;
        --runner) runner_override=${2:?missing runner}; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done
if [[ -n "$host_test_filter" ]]; then
    [[ "$action" == host-test ]] || { echo '--filter requires host-test' >&2; exit 2; }
    export ALUMINOS_HOST_TEST_FILTER="$host_test_filter"
fi
if [[ -n "$usb_ethernet" && ( "$action" != run || "$usb_ethernet" != hub && "$usb_ethernet" != auto && ! "$usb_ethernet" =~ ^[0-9]+-[0-9]+(\.[0-9]+)*$ ) ]]; then
    echo "--usb-ethernet requires run and optionally a physical USB port" >&2; exit 2
fi
if [[ -n "$gpu_selection" ]]; then
    if [[ ( "$action" != run && "$action" != quake-linux ) || ( "$machine" != mind && "$machine" != thinkpad ) || ( "$gpu_selection" != nvidia && "$gpu_selection" != intel && ( "$gpu_selection" != virtio || "$action" != run ) ) ]]; then
        echo '--gpu requires run or quake-linux on --machine mind/thinkpad and a supported GPU (nvidia, intel, or virtio for run)' >&2; exit 2
    fi
    if [[ "$gpu_selection" == intel ]]; then export ALUMINOS_INTEL_GPU=1; else export ALUMINOS_INTEL_GPU=0; fi
fi
if [[ "$action" == deploy-physical && ( -z "$machine" || -n "$image_case" || -n "$runner_override" || "$target" != all ) ]]; then
    echo 'deploy-physical requires --machine without --case, --runner or --target' >&2; exit 2
fi
if [[ "$action" == deploy-physical ]]; then
    if [[ "$deploy_ext4_set" == 0 ]]; then
        ALUMINOS_DEPLOY_EXT4=$(python3 "$root/scripts/machine_config.py" "$machine" physical.ext4)
    fi
    if [[ "$deploy_esp_set" == 0 ]]; then
        ALUMINOS_DEPLOY_ESP=$(python3 "$root/scripts/machine_config.py" "$machine" physical.esp)
        [[ -n "$ALUMINOS_DEPLOY_ESP" ]] || ALUMINOS_DEPLOY_ESP=/boot/EFI/AluminOS
    fi
    if [[ "$deploy_bootnext_set" == 0 ]]; then
        ALUMINOS_DEPLOY_BOOTNEXT=$(python3 "$root/scripts/machine_config.py" "$machine" physical.bootnext)
    fi
    if [[ -z "$journal_peer" ]]; then
        journal_peer=$(python3 "$root/scripts/machine_config.py" "$machine" physical.journal_peer)
    fi
fi
# Machine inventory supplies hardware; the same dispatcher handles every runner.
if [[ "$action" == build || "$action" == run ]]; then
    [[ -n "$machine" && "$target" == all && -z "$runner_override" ]] || { echo 'build/run require --machine; architecture and runner come from inventory' >&2; exit 2; }
    target=$(python3 "$root/scripts/machine_config.py" "$machine" arch)
    runner_override=$(python3 "$root/scripts/machine_config.py" "$machine" runner)
    graphics=$(python3 "$root/scripts/machine_config.py" "$machine" graphics)
    if [[ "$action" == build && -n "$image_case" ]]; then echo 'select applications at runtime, not during build' >&2; exit 2; fi
    if [[ "$action" == run ]]; then
        if [[ -n ${ALUMINOS_CURRENT_ENGINE:-} ]]; then
            echo 'ALUMINOS_CURRENT_ENGINE is a build input, not a runtime selection' >&2
            exit 2
        fi
        case "$image_case" in ""|browser|browser-nvidia) image_case=browser ;; boot-console|boot-network|boot-reboot|boot-recovery|boot-watchdog|vkquake|intel-offscreen) ;; *) echo 'unknown runtime application' >&2; exit 2 ;; esac
    fi
elif [[ -n "$machine" ]]; then
    target=$(python3 "$root/scripts/machine_config.py" "$machine" arch)
    runner_override=$(python3 "$root/scripts/machine_config.py" "$machine" runner)
fi
case "$action" in intel-gpu-hold|intel-gpu-release|intel-gpu-check|intel-gpu-prepare|intel-gpu-test|usb-audio-sink-check|usbip-fixture-check|intel-qemu-build|qemu-usb-build|usb-fixture-check|usb-fixture-prepare|system-check|quake-linux|quake-linux-build|git-build|ext4-check|fs-bench|vfio|vfio-setup|build|run|host-test|arch-check|deploy-physical) ;; *) echo 'unknown runner action' >&2; exit 2 ;; esac
if [[ ( "$action" == intel-gpu-check || "$action" == intel-gpu-prepare || "$action" == intel-gpu-hold || "$action" == intel-gpu-release ) && ( ( "$machine" != mind && "$machine" != thinkpad ) || -n "$image_case" ) ]]; then
    echo 'Intel hardware qualification requires --machine mind or thinkpad without --case' >&2; exit 2
fi
if [[ "$action" == usb-fixture-* && ( -z "$machine" || -n "$image_case" ) ]]; then
    echo 'usb-fixture-prepare requires --machine without --case' >&2; exit 2
fi
if [[ ( "$action" == quake-linux-build || "$action" == quake-linux ) && ( "$target" != x86_64 || -n "$image_case" || ( -n "$runner_override" && "$runner_override" != mind ) ) ]]; then
    echo 'quake-linux-build requires --target x86_64 on mind, without --case' >&2; exit 2
fi
if [[ "$action" == ext4-check && ( ( "$target" != aarch64 && "$target" != x86_64 ) || -n "$image_case" ) ]]; then
    echo 'ext4-check requires one explicit --target without --case' >&2; exit 2
fi
if [[ "$action" == fs-bench && ( "$target" != aarch64 || -n "$image_case" || ( -n "$runner_override" && "$runner_override" != spark-3 ) ) ]]; then
    echo 'fs-bench requires --target aarch64 on spark-3, without --case' >&2; exit 2
fi
if [[ ( "$action" == vfio || "$action" == vfio-setup ) && ( "$target" != x86_64 || -n "$image_case" ) ]]; then
    echo 'vfio requires --target x86_64, no --case, and --timeout <= 300 (seconds per cycle)' >&2; exit 2
fi
if [[ "$action" == git-build && ( "$target" == all || -n "$image_case" ) ]]; then
    echo 'git-build requires one native machine without --case' >&2; exit 2
fi
case "$target" in aarch64|x86_64|all) ;; *) echo 'Invalid target' >&2; exit 2 ;; esac
if [[ -n "$runner_override" ]]; then
    if [[ "$target" == aarch64 && "$runner_override" =~ ^spark-[123]$ ]]; then :
    elif [[ "$target" == x86_64 && ( "$runner_override" == mind || "$runner_override" == thinkpad ) ]]; then :
    else echo 'ARM runners are spark-1/2/3; x86 execution uses mind or thinkpad' >&2; exit 2
    fi
fi
case "$image_case" in ""|boot-console|boot-network|boot-reboot|boot-recovery|boot-watchdog|intel-offscreen|vkquake|nvidia|nvidia-retained|mesa-nvidia|browser-nvidia|smp|smp-topology|smp-runtime|smp-deadlines|smp-memory|smp-scheduler|smp-personality|smp-host|smp-foreign|smp-http-stress|smp-browser-owner|pass|fail|component-fatal|capacity|malformed-table|memory-post|write-text|write-rodata|execute-data|retired-alias|display|primary-idle|input|threads|text|network|cxx|cxx-ext4|profile-ext4|browser-ext4|git-ext4|browser|browser-smp|browser-google|browser-speedometer|browser-google-smp|browser-speedometer-smp|mapping-benchmark|memory-compare|owner-ledger|audio|browser-audio|browser-scanout|browser-gpu|browser-gpu-smp|browser-desktop-media|ext4-namespace|ext4-read|ext4-replay|block|block-ro|block-short-used|block-bad-used-id|block-timeout) ;; *) echo 'Invalid image case' >&2; exit 2 ;; esac
if [[ ( "$image_case" == nvidia || "$image_case" == nvidia-retained || "$image_case" == browser-nvidia || "$image_case" == mesa-nvidia || "$image_case" == vkquake ) && ( "$action" != build && "$action" != run && "$action" != host-test ) ]]; then
    echo 'nvidia requires explicit x86_64 build, run or host-test' >&2; exit 2
fi
case "$image_case:$target" in
    browser-scanout:aarch64|browser-gpu-smp:aarch64) ;;
    browser-scanout:*|browser-gpu-smp:*) echo 'Selected profile requires aarch64' >&2; exit 2 ;;
    audio:all|browser-audio:all|browser-gpu:all|browser-desktop-media:all|block:all|block-ro:all|block-short-used:all|block-bad-used-id:all|block-timeout:all) echo 'Selected profile requires one explicit architecture' >&2; exit 2 ;;
esac
[[ "$timeout" =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid timeout' >&2; exit 2; }
if [[ "$action" == run && "$image_case" == browser && ( "${ALUMINOS_DIAGNOSTIC:-}" == smp-deadlines || "${ALUMINOS_DIAGNOSTIC:-}" == smp-http-stress ) && ( "$gpu_selection" == virtio || "$target" == aarch64 ) ]]; then
    # Finite virtual qualifications: 600,000 deadline samples or 10,000 TLS requests.
    limit=1260
    if [[ "$ALUMINOS_DIAGNOSTIC" == smp-http-stress ]]; then limit=2400; fi
    if [[ ${#timeout} -gt 4 || "$timeout" -gt "$limit" ]]; then
        echo "Virtual diagnostic timeout must be 1..$limit seconds" >&2; exit 2
    fi
elif [[ ( "$action" == vfio || "$action" == vfio-setup || ( "$action" == run && ( "$image_case" == browser || "$image_case" == vkquake || "$image_case" == intel-offscreen ) ) ) && ( ${#timeout} -gt 3 || "$timeout" -gt 300 ) ]]; then
    echo 'VFIO timeout must be 1..300 seconds per cycle' >&2; exit 2
fi
if [[ -n ${ALUMINOS_VFIO_CYCLES:-} ]]; then
    if [[ "$action" != run || ( "$image_case" != browser && "$image_case" != intel-offscreen ) || ! "$ALUMINOS_VFIO_CYCLES" =~ ^[12]$ ]]; then
        echo 'ALUMINOS_VFIO_CYCLES requires browser-nvidia run and 1 or 2' >&2; exit 2
    fi
    if [[ ${ALUMINOS_VFIO_BROWSER_OBSERVE:-0} == 1 && "$ALUMINOS_VFIO_CYCLES" != 1 ]]; then
        echo 'Browser observation requires one cycle' >&2; exit 2
    fi
fi
if [[ "$action" == run && "$image_case" == browser && -n ${ALUMINOS_VFIO_DRAG_SECONDS:-} ]]; then
    drag_seconds=$ALUMINOS_VFIO_DRAG_SECONDS
    if [[ ! "$drag_seconds" =~ ^[1-9][0-9]*$ || ${#drag_seconds} -gt 3 ]] || (( drag_seconds >= timeout )); then
        echo 'VFIO drag-seconds must be positive and less than --timeout' >&2; exit 2
    fi
fi
if [[ -n "$qemu_pinning" && ! "$qemu_pinning" =~ ^[0-9]+(,[0-9]+)*:[0-9]+$ ]]; then echo "Invalid pinning" >&2; exit 2; fi

if [[ "$intel_host_only" == true ]]; then
    [[ "$action" == intel-gpu-check && ( "$machine" == mind || "$machine" == thinkpad ) ]] || { echo '--host-only requires intel-gpu-check --machine mind or thinkpad' >&2; exit 2; }
    action=intel-gpu-host-check
fi

run_one() (
    local arch=$1 runner remote status=0 evidence jobs=
    local ssh_options=(-o BatchMode=yes -o ControlMaster=auto -o ControlPersist=60 -o "ControlPath=$HOME/.ssh/aluminos-%C")
    export RSYNC_RSH="ssh -o BatchMode=yes -o ControlMaster=auto -o ControlPersist=60 -o ControlPath=$HOME/.ssh/aluminos-%C"
    case "$arch" in
        aarch64) runner=spark-3 ;;
        x86_64) runner=mind ;;
    esac
    if [[ -n "$runner_override" ]]; then runner=$runner_override; fi
    # Nudge x86_64 desktop callers toward the zero-SSH local loop for fast checks.
    if [[ "$(uname -m)" == x86_64 && "$arch" == x86_64 ]]; then
        if [[ "$action" == arch-check ]]; then
            echo 'Tip: run `scripts/local-check.sh arch` locally (<1s, no SSH/rsync).' >&2
        elif [[ "$action" == host-test ]]; then
            echo 'Tip: for fast edit/test loops on this desktop, run `scripts/local-check.sh test -p <crate>` (or `bare-check`) locally before remote verification.' >&2
        fi
    fi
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
    # EXIT runs after allocation, including for early discovery and sync failures.
    mkdir -p "$root/target/remote-locks" || return $?
    local lock_fd old_run lock_start
    exec {lock_fd}>"$root/target/remote-locks/$runner.lock"
    lock_start=$(span_now)
    flock "$lock_fd" || return $?
    local history="$root/target/remote-evidence/$runner"
    mkdir -p "$history" || return $?
    # Reserve one of the 20 retained slots for this run while holding the runner lock.
    local expired
    expired=$(find "$history" -mindepth 1 -maxdepth 1 -type d \
        -name 'run.[[:alnum:]][[:alnum:]][[:alnum:]][[:alnum:]][[:alnum:]][[:alnum:]][[:alnum:]][[:alnum:]]' \
        -printf '%T@ %f\n' | sort -nr | tail -n +20 | cut -d' ' -f2) || return $?
    while IFS= read -r old_run; do
        if [[ -n "$old_run" ]]; then rm -r -- "$history/$old_run" || return $?; fi
    done <<< "$expired"
    evidence=$(mktemp -d "$history/run.XXXXXXXX") || return $?
    trap 'span_result=$?; printf "%s\n" "$span_result" > "$evidence/exit-status"' EXIT
    span_record local_lock_wait "$lock_start" 0
    remote=$(span_run ssh_discovery ssh "${ssh_options[@]}" "$runner" 'mkdir -p "$HOME/Projects/AluminOS-build"; realpath "$HOME/Projects/AluminOS-build"') || return $?
    [[ "$remote" == /home/crab/Projects/AluminOS-build ]] || { echo 'Unexpected remote directory' >&2; return 1; }
    echo "Runner: $runner; checkout: $remote"
    # An edit made during the previous remote build may predate its artifacts.
    # Compare content and timestamp transferred inputs at installation on the runner.
    span_run source_rsync rsync -a --checksum --no-times --delete --stats --exclude=/.git --exclude=target/ --exclude=/artifacts/ --exclude=/.cache/ --exclude=/.venv --exclude=node_modules/ --exclude=__pycache__/ --exclude='*.pyc' --exclude=/tests/virtio-gpu/evidence "$root/" "$runner:$remote/" || return $?
    if [[ "$action" == build || "$action" == run ]]; then
        local revision name url pinned staging
        while read -r revision name url; do
            [[ -e "$root/../$name/.git" ]] || continue
            pinned="$remote/target/desktop-sources/$revision.git"
            if ssh -n "${ssh_options[@]}" "$runner" "git --git-dir='$pinned' cat-file -e '$revision^{tree}'" 2>/dev/null; then continue; fi
            staging=$(mktemp -d) || return $?
            git init -q --bare "$staging" &&
                git --git-dir="$staging" fetch -q --depth=1 "file://$root/../$name" "$revision:refs/heads/pinned" &&
                rsync -a --mkpath "$staging/" "$runner:$pinned/" || { rm -rf "$staging"; return 1; }
            rm -rf "$staging"
        done < "$root/toolchains/cxx/current/desktop-sources.lock"
        local engine_digest engine_name engine_url engine_commit engine_local engine_remote
        while read -r engine_digest engine_name engine_url; do
            [[ "$engine_name" == ladybird.tar.gz ]] || continue
            engine_commit=${engine_url##*/}
            engine_local="$root/target/engine-sources/$engine_digest.tar.gz"
            if [[ ! -f "$engine_local" && -e "$root/../DerpBird/vendor/ladybird/.git" ]]; then
                python3 -B -c 'import gzip, hashlib, pathlib, subprocess, sys
checkout, commit, digest, out = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3], pathlib.Path(sys.argv[4])
if subprocess.run(["git", "-C", str(checkout), "cat-file", "-e", f"{commit}^{{commit}}"], capture_output=True).returncode != 0:
    sys.exit(0)
tar = subprocess.run(["git", "-C", str(checkout), "archive", "--format=tar", f"--prefix=DerpBird-engine-{commit}/", commit], check=True, capture_output=True).stdout
payload = gzip.compress(tar, compresslevel=6, mtime=0)
if hashlib.sha256(payload).hexdigest() == digest:
    out.parent.mkdir(parents=True, exist_ok=True)
    part = out.with_suffix(".partial")
    part.write_bytes(payload)
    part.replace(out)
' "$root/../DerpBird/vendor/ladybird" "$engine_commit" "$engine_digest" "$engine_local" || return $?
            fi
            [[ -f "$engine_local" ]] || continue
            engine_remote="$remote/target/engine-sources/$engine_digest.tar.gz"
            if ssh -n "${ssh_options[@]}" "$runner" "printf '%s  %s\n' '$engine_digest' '$engine_remote' | sha256sum -c --status 2>/dev/null || printf '%s  %s\n' '$engine_digest' '$remote/target/ladybird-upgrade/prepared-current/ladybird.tar.gz' | sha256sum -c --status 2>/dev/null"; then
                continue
            fi
            span_run engine_source_rsync rsync -a --mkpath "$engine_local" "$runner:$engine_remote" || return $?
        done < "$root/toolchains/cxx/current/source.lock"
    fi
    if [[ -n "${ALUMINOS_NETWORK_CODE:-}" ]]; then
        span_run firmware_rsync rsync -a --protect-args -- "$ALUMINOS_NETWORK_CODE" "$runner:$remote/network-firmware.fd" || return $?
    fi
    # SSH joins command arguments into a remote shell string. Quote every slot,
    # including optional fields, so settings retain their positions.
    local remote_command name argument
    printf -v remote_command 'bash -s -- %q %q %q %q %q %q %q %q %q %q %q %q %q' "$remote" "$action" "$arch" "$timeout" "$image_case" "$qemu_pinning" "$jobs" "$machine" "$usb_ethernet" "$gpu_selection" "$journal_peer" "$boot_media" "$stress_seed"
    # These are explicit runner-local paths/settings. Forward values literally;
    # the selected image's existing validators own admission and pin checking.
    for name in ALUMINOS_VM_MEMORY_MIB ALUMINOS_VM_INTERACTIVE ALUMINOS_VM_HOST_INPUT ALUMINOS_VM_ROOT_SNAPSHOT ALUMINOS_DEPLOY_EXT4 ALUMINOS_DEPLOY_ESP ALUMINOS_DEPLOY_BOOTNEXT ALUMINOS_DEPLOY_VERIFY_ONLY ALUMINOS_DEPLOY_REBOOT ALUMINOS_DEPLOY_WATCHDOG ALUMINOS_HOST_TEST_FILTER ALUMINOS_DESKTOP_MEDIA_FIXTURE ALUMINOS_STRESS_CIPHER ALUMINOS_SNTP_SERVER ALUMINOS_INTEL_GPU ALUMINOS_INTEL_SUBMISSION ALUMINOS_VFIO_LPSS_I2C ALUMINOS_VFIO_WIFI ALUMINOS_WIFI_PROFILE ALUMINOS_NVME ALUMINOS_USB_COMPOSITE ALUMINOS_USB_INPUT ALUMINOS_USB_CONTROLLERS ALUMINOS_USB_AUDIO ALUMINOS_USB_SPEED ALUMINOS_USB_NETWORK ALUMINOS_USB_NETWORK_MODE ALUMINOS_USB_POINTER ALUMINOS_USB_HUBS ALUMINOS_USB_STORAGE ALUMINOS_USB_STORAGE_MODEL ALUMINOS_USB_STORAGE_CANCEL ALUMINOS_VKQUAKE_FILE_TRACE ALUMINOS_EXT4_READ_DIAGNOSTIC ALUMINOS_DIAGNOSTIC ALUMINOS_VKQUAKE_OBSERVE ALUMINOS_VKQUAKE_LINUX_COMPRESSION ALUMINOS_VKQUAKE_GPU_TIMING ALUMINOS_VKQUAKE_VSYNC ALUMINOS_FS_BENCH_RESUME ALUMINOS_VFIO_OBSERVATION_VIDEO ALUMINOS_VFIO_CYCLES ALUMINOS_VFIO_VIDEO_STABILITY ALUMINOS_DISPLAY_MODES ALUMINOS_VFIO_BROWSER_ANIMATION ALUMINOS_VFIO_BROWSER_PROFILE ALUMINOS_VFIO_BROWSER_SCROLL ALUMINOS_VFIO_BROWSER_VIDEO ALUMINOS_VFIO_BROWSER_WINDOWS ALUMINOS_VFIO_BROWSER_OBSERVE ALUMINOS_VFIO_DRAG_SECONDS CLANG LLVM_AR ALUMINOS_DERP_ORIGIN ALUMINOS_DERP_ROOT ALUMINOS_AUDIO_QEMU ALUMINOS_AUDIO_SLIRP ALUMINOS_AUDIO_PLATFORM ALUMINOS_AUDIO_BROWSER_MEMORY ALUMINOS_AUDIO_CODEC ALUMINOS_AUDIO_CONTROL_TEST ALUMINOS_AUDIO_NEGATIVE ALUMINOS_AUDIO_LIFECYCLE ALUMINOS_AUDIO_TEARDOWN ALUMINOS_INPUT_LATENCY ALUMINOS_PAGE_LOAD ALUMINOS_DEADLINE_TRACE ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS ALUMINOS_NATIVE_IDLE_POLICY; do
        if [[ -v "$name" ]]; then
            printf -v argument ' %q' "$name=${!name}"
            remote_command+=$argument
        fi
    done
    span_start=$(span_now)
    ssh "${ssh_options[@]}" "$runner" "$remote_command" <<'REMOTE' 2>&1 | tee "$evidence/session.log" || status=$?
set -euo pipefail
cd "$1"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
if [[ -n "${7:-}" ]]; then export CARGO_BUILD_JOBS="$7"; else unset CARGO_BUILD_JOBS; fi
unset ALUMINOS_X86_SMP_NEGATIVE
for setting in "${@:14}"; do export "$setting"; done
machine=${8:-}
if [[ -n "$machine" ]]; then
    export ALUMINOS_MACHINE="$machine"
    export ALUMINOS_ARCH=$(python3 scripts/machine_config.py "$machine" arch)
fi
export ALUMINOS_VFIO_ESP="$PWD/target/system/${machine:-mind}/fat"
export ALUMINOS_VKQUAKE_ASSETS="$PWD/target/vkquake-port/id1"
if [[ -n "${6:-}" ]]; then export ALUMINOS_QEMU_PINNING="$6"; else unset ALUMINOS_QEMU_PINNING; fi
if [[ -f "$PWD/network-firmware.fd" ]]; then export ALUMINOS_NETWORK_CODE="$PWD/network-firmware.fd"; fi
vfio_pinning=()
if [[ -n "${6:-}" ]]; then vfio_pinning=(--pinning "$6"); fi
if [[ "$2" == deploy-physical ]]; then
    if [[ "$ALUMINOS_DEPLOY_VERIFY_ONLY" != 1 ]]; then
        python3 -B scripts/machine.py check-fresh --machine "$machine"
    fi
    deploy_args=("target/system/${machine}" --esp "$ALUMINOS_DEPLOY_ESP")
    journal_peer=${11:-}
    if [[ -n "$ALUMINOS_DEPLOY_EXT4" ]]; then deploy_args+=(--ext4 "$ALUMINOS_DEPLOY_EXT4"); fi
    if [[ -n "$journal_peer" ]]; then deploy_args+=(--journal-peer "$journal_peer"); fi
    if [[ -n "$ALUMINOS_DEPLOY_BOOTNEXT" ]]; then deploy_args+=(--bootnext "$ALUMINOS_DEPLOY_BOOTNEXT"); fi
    if [[ "$ALUMINOS_DEPLOY_VERIFY_ONLY" == 1 ]]; then deploy_args+=(--verify-only); fi
    if [[ "$ALUMINOS_DEPLOY_WATCHDOG" == 0 ]]; then deploy_args+=(--no-watchdog); fi
    if [[ "$ALUMINOS_DEPLOY_REBOOT" == 1 ]]; then deploy_args+=(--reboot); fi
    exec sudo -n python3 -B toolchains/boot/install_physical.py "${deploy_args[@]}"
fi
if [[ "$2" == quake-linux ]]; then
    exec sudo -n env ALUMINOS_INTEL_GPU="${ALUMINOS_INTEL_GPU:-0}" ALUMINOS_VKQUAKE_FILE_TRACE="${ALUMINOS_VKQUAKE_FILE_TRACE:-0}" systemd-inhibit --what=sleep --mode=block --why='vkQuake Linux comparison' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" --esp "$ALUMINOS_VFIO_ESP" --linux-game target/vkquake-linux/image.json --game-vsync "${ALUMINOS_VKQUAKE_VSYNC:-1}" --game-gpu-timing "${ALUMINOS_VKQUAKE_GPU_TIMING:-0}"
fi
if [[ "$2" == quake-linux-build ]]; then
    exec python3 toolchains/vkquake/linux.py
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
if [[ "$2" == intel-gpu-hold || "$2" == intel-gpu-release ]]; then
    exec sudo -n python3 -B scripts/intel_gpu_probe.py "--${2#intel-gpu-}"
fi
if [[ "$2" == intel-gpu-host-check ]]; then
    exec python3 -B scripts/intel_gpu_probe.py --host-only
fi
if [[ "$2" == intel-gpu-check || "$2" == intel-gpu-prepare || "$2" == intel-gpu-test ]]; then
    python3 -B toolchains/mesa/test_target.py
    python3 -B -m unittest discover -s toolchains/mesa -p test_dispatch.py
    python3 -B scripts/test-intel-firmware.py
    python3 -B scripts/test-intel-gpu-probe.py
    python3 -B scripts/test-machine.py
    python3 -B scripts/test-vfio-gpu.py
    python3 -B tests/desktop-ux/test_trace_reader.py
    python3 -B tests/desktop-ux/test_window_lifecycle.py
    cargo +nightly-2026-10-26 test -p aluminos-platform-tests --lib
    if [[ "$2" == intel-gpu-test ]]; then
        python3 -B toolchains/mesa/test_application.py
        exec python3 -B toolchains/mesa/test_wsi.py --headers /usr/include
    fi
    igd_args=(--submission "${ALUMINOS_INTEL_SUBMISSION:-guc}")
    if [[ "$2" == intel-gpu-prepare ]]; then igd_args+=(--prepare); fi
    exec sudo -n python3 -B scripts/intel_gpu_probe.py --timeout "$4" "${igd_args[@]}"
fi
if [[ "$2" == usb-audio-sink-check ]]; then
    python3 -B scripts/test-usb-audio-sink.py --unit
    mkdir -p target/usb-audio-sink
    cc -std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror scripts/native/usb_audio_sink.c -o target/usb-audio-sink/probe $(pkg-config --cflags --libs libpipewire-0.3)
    exec python3 -B scripts/test-usb-audio-sink.py target/usb-audio-sink/probe
fi
if [[ "$2" == usbip-fixture-check ]]; then
    python3 -B scripts/test-usbip-fixture.py
    python3 -B scripts/test-usbip-composite.py
    python3 -B scripts/test-usbip-worker.py
    mkdir -p target/usbip-fixture
    cc -std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror scripts/native/usbip_iso_probe.c -o target/usbip-fixture/iso-probe
    cc -std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror scripts/native/usbip_composite_probe.c -o target/usbip-fixture/composite-probe
    sudo -n python3 -B scripts/usbip_fixture.py target/usbip-fixture/iso-probe
    exec sudo -n python3 -B scripts/usbip_worker.py --probe target/usbip-fixture/composite-probe
fi
if [[ "$2" == intel-qemu-build ]]; then
    exec bash toolchains/qemu/net-header/build-intel.sh
fi
if [[ "$2" == qemu-usb-build ]]; then
    exec python3 -B toolchains/qemu/arm-net/enable-usb.py
fi
if [[ "$2" == usb-fixture-prepare || "$2" == usb-fixture-check ]]; then
    python3 -B scripts/test-usb-gadget.py
    python3 -B scripts/usb_gadget.py
    if [[ "$2" == usb-fixture-check ]]; then
        sudo -n python3 -B scripts/usb_gadget.py --probe
    fi
    exit
fi
# Installation is intentionally explicit, not performed by the harness.
if [[ "$2" == vfio || "$2" == vfio-setup ]]; then
    vfio_args=()
    if [[ "$2" == vfio-setup ]]; then vfio_args+=(--reserve); fi
    if [[ -n ${ALUMINOS_VFIO_ESP:-} ]]; then vfio_args+=(--esp "$ALUMINOS_VFIO_ESP"); fi
    exec sudo -n systemd-inhibit --what=sleep --mode=block --why='AluminOS VFIO diagnostic' python3 scripts/vfio-gpu.py --seconds "$4" "${vfio_pinning[@]}" "${vfio_args[@]}"
fi
if [[ "$2" == system-check ]]; then
    python3 -B toolchains/ext4/test_browser_volume.py
    python3 -B scripts/test-machine.py
    python3 -B -m unittest discover -s tests/build-pipeline
    python3 -B scripts/test-system-vm.py
    python3 -BS -m unittest scripts.test_mind_verify
    python3 -B scripts/test-compositor-batch.py
    python3 -B scripts/test-compositor-stop.py
    python3 -B scripts/test-compositor-async.py
    python3 -B tests/desktop-ux/test_shell_refresh.py
    python3 -B tests/desktop-ux/test_gpu_scheduling.py
    python3 -B tests/desktop-ux/test_browser_animation.py
    python3 -B tests/desktop-ux/test_gpu_samples.py
    python3 -B tests/desktop-ux/test_architecture_metrics.py
    cargo +nightly-2026-10-26 test -p aluminos-block --test cache
    cargo +nightly-2026-10-26 test --manifest-path personality/libc/runtime/Cargo.toml --test boundary fcntl
    python3 -B toolchains/mesa/test_present_wait.py
    cargo +nightly-2026-10-26 test --manifest-path services/executor/Cargo.toml
    python3 -B scripts/test-vfio-gpu.py
    python3 -B tests/x86-platform/test_clock_evidence.py
    python3 -B tests/desktop-ux/test_mesa_runtime.py
    python3 -B tests/desktop-ux/test_browser_profile.py
    python3 -B toolchains/cxx/current/test_current_runtime_recipe.py
    python3 -B toolchains/cxx/current/test_rebuild_engine.py
    python3 -B toolchains/cxx/current/test_freeze.py
    python3 -B toolchains/git/test_build.py
    cargo +nightly-2026-10-26 test -p aluminos-memory --test owned_tables partial_retirement_preserves_neighbors_and_translation_identity
    cargo +nightly-2026-10-26 test -p xtask --lib --bin xtask --test block
    exit
fi
cargo_command=(cargo +nightly-2026-10-26)
export RUST_BACKTRACE=1
if [[ "$3" == x86_64 && "$(hostname)" == lunarempire ]]; then
    export CARGO_HOME="$HOME/Projects/AluminOS-mind/target/cargo-home"
    unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS LD_PRELOAD LD_AUDIT LD_LIBRARY_PATH
fi
"${cargo_command[@]}" --version
case_args=()
if [[ -n "${5:-}" ]]; then case_args=(--case "$5"); fi
read_diagnostic_args=()
case "${ALUMINOS_EXT4_READ_DIAGNOSTIC:-0}" in
    0) ;;
    1) [[ "$2" == run && ( "${5:-}" == vkquake || "${5:-}" == browser ) ]] || { echo "Read diagnostic requires a system workload" >&2; exit 2; }; read_diagnostic_args=(--ext4-read-diagnostic) ;;
    *) echo "ALUMINOS_EXT4_READ_DIAGNOSTIC must be 0 or 1" >&2; exit 2 ;;
esac
if [[ "$2" == run ]]; then
    ethernet_args=()
    if [[ "${9:-}" == hub ]]; then ethernet_args=(--usb-hub);
    elif [[ -n "${9:-}" ]]; then ethernet_args=(--usb-ethernet "$9"); fi
    if [[ -n "${13:-}" ]]; then ethernet_args+=(--stress-seed "${13}"); fi
    if [[ -n "${11:-}" ]]; then ethernet_args+=(--journal-peer "${11}"); fi
    if [[ -n "${12:-}" ]]; then ethernet_args+=(--boot-media "${12}"); fi
    gpu_args=()
    if [[ -n "${10:-}" ]]; then gpu_args=(--gpu "${10}"); fi
    exec python3 scripts/machine.py run "${gpu_args[@]}" "${ethernet_args[@]}" --machine "$machine" --application "${5:-browser}" --timeout "$4"
fi
if [[ "$2" == build ]]; then
    exec python3 scripts/machine.py build --machine "$machine"
fi
"${cargo_command[@]}" xtask "$2" --target "$3" --timeout "$4" "${case_args[@]}"
REMOTE
    span_record remote_execution "$span_start" "$status"
    span_start=$(span_now)
    local collection_status=0
    local -a reader=()
    # Passthrough runs create root-owned fixture directories on the runner.
    if [[ "$usb_ethernet" == hub || -n "$boot_media" || "$gpu_selection" == intel ]]; then
        reader=(--rsync-path='sudo -n rsync')
    fi
    # Fetch only this invocation's results, never the accumulated run history.
    # Raw disks stay in the remote invocation, including failed candidates.
    # Validators and screenshot extraction finish there before collection;
    # summary.json retains remote_directory for inspection of these originals.
    local invocation
    while IFS= read -r invocation; do
        [[ "$invocation" =~ ^run-[0-9]+-[0-9]+$ ]] || continue
        mkdir -p "$evidence/logs/$invocation"
        rsync -am "${reader[@]}" --filter="merge $root/scripts/evidence.filter" "$runner:$remote/target/xtask/logs/$invocation/" "$evidence/logs/$invocation/" || { status=1; collection_status=1; }
    done < <(sed -n "s|^Invocation: $remote/target/xtask/logs/||p" "$evidence/session.log")
    span_record artifact_collection "$span_start" "$collection_status"
    span_run report_generation python3 "$root/xtask/report.py" "$evidence" --runner "$runner" --remote "$remote" --exit-code "$status" || status=1
    echo "Evidence: $evidence (build tree: $remote)"
    # run_one is a subshell; returning closes its lock descriptor on every path.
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
