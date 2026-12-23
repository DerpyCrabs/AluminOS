#!/bin/bash
# Host-only checks. Sourcing guest-init never calls boot() or touches a host seat.
set -e
source "$(dirname "$0")/guest-init"

reject() {
    if "$@"; then
        printf 'unexpected success: %s\n' "$*" >&2
        exit 1
    fi
}

options console=ttyS0
check_graphics_environment <(printf '%s\0' VK_DRIVER_FILES=/a2000/benchmark.json WLR_RENDERER=vulkan)
reject check_graphics_environment <(printf '%s\0' VK_DRIVER_FILES=/unrelated.json)
for key in NVK_DEBUG VKD3D_CONFIG MESA_VK_WSI_DEBUG WLR_DRM_NO_MODIFIERS nvk_ssbo_align_4b; do
    reject check_graphics_environment <(printf '%s\0' VK_DRIVER_FILES=/a2000/benchmark.json "$key=1")
done
[[ $driver == nouveau && $duration == 10 ]]
options a2000.driver=nova a2000.seconds=300
[[ $driver == nova && $duration == 300 ]]
for value in 0 08 301 -1 1+1 1.5 ''; do
    reject options "a2000.seconds=$value"
done
reject options a2000.driver=../nouveau
reject options a2000.driver=nvidia-drm
options a2000.driver=nova-kms a2000.cyberpunk-scanout=1
[[ $diagnostic == cyberpunk-scanout ]]
reject options a2000.driver=nouveau a2000.cyberpunk-scanout=1
reject options a2000.driver=nova-kms a2000.cyberpunk-scanout=2
reject options a2000.driver=nova-kms a2000.cyberpunk-scanout=1 a2000.icd=1
options a2000.driver=nova-kms a2000.cyberpunk-r615=1
[[ $diagnostic == cyberpunk-r615 && $sample_r615 == 0 ]]
options a2000.driver=nova-kms a2000.cyberpunk-r615-vram=1
[[ $diagnostic == cyberpunk-r615 && $sample_r615 == 1 ]]
reject options a2000.driver=nova-kms a2000.cyberpunk-r615-vram=1 a2000.cyberpunk-r615=1
reject options a2000.driver=nvidia a2000.cyberpunk-r615-vram=1
reject options a2000.driver=nova-kms a2000.cyberpunk-r615-vram=2
reject options a2000.driver=nvidia a2000.cyberpunk-r615=1
reject options a2000.driver=nova-kms a2000.cyberpunk-r615=1 a2000.icd=1
reject options a2000.driver=nova-kms a2000.cyberpunk-r615=2
options a2000.driver=nova-kms a2000.cyberpunk-vram=1
[[ $diagnostic == cyberpunk-vram ]]
reject options a2000.driver=nova-kms a2000.cyberpunk-scanout=1 a2000.cyberpunk-vram=1
reject options a2000.driver=nvidia a2000.cyberpunk-vram=1
options a2000.driver=nova-kms a2000.cyberpunk-play=1
[[ $diagnostic == cyberpunk-play ]]
reject options a2000.driver=nova-kms a2000.cyberpunk-play=1 a2000.icd=1
reject options a2000.driver=nouveau a2000.cyberpunk-play=1
reject options a2000.driver=nova-kms a2000.cyberpunk-play=2
options a2000.driver=nova-kms a2000.mixed=1
[[ $diagnostic == mixed ]]
reject options a2000.driver=nvidia a2000.mixed=1
reject options a2000.driver=nouveau a2000.mixed=1
reject options a2000.driver=nova a2000.mixed=1
reject options a2000.driver=nova-kms a2000.mixed=2
reject options a2000.driver=nova-kms a2000.mixed=1 a2000.cuda=1
for target in nvidia nova-kms; do
    options a2000.cuda=1 "a2000.driver=$target"
    [[ $diagnostic == cuda && $driver == "$target" ]]
    options a2000.cuda-ai=1 "a2000.driver=$target"
    [[ $diagnostic == cuda-ai && $driver == "$target" ]]
    reject options "a2000.driver=$target" a2000.cuda-ai=2
    reject options "a2000.driver=$target" a2000.cuda=1 a2000.cuda-ai=1
    reject options "a2000.driver=$target" a2000.cuda=2
    reject options "a2000.driver=$target" a2000.icd=1 a2000.cuda=1
    reject options "a2000.driver=$target" a2000.cuda=1 a2000.vram=1
    options a2000.icd-draw=1 "a2000.driver=$target"
    [[ $diagnostic == icd && $icd_draw == 1 ]]
    options a2000.icd=1 "a2000.driver=$target"
    [[ $icd_draw == 0 ]]
    [[ $diagnostic == icd && $driver == "$target" ]]
done
reject options a2000.driver=nova a2000.cuda=1
reject options a2000.driver=nouveau a2000.cuda=1
reject options a2000.driver=nouveau a2000.icd=1
reject options a2000.driver=nouveau a2000.icd-draw=1
reject options a2000.driver=nvidia a2000.icd-draw=1 a2000.icd=1
reject options a2000.driver=nova a2000.icd=1
reject options a2000.driver=nvidia a2000.icd=2
reject options a2000.driver=nvidia a2000.vram=1 a2000.icd=1
reject options a2000.driver=nvidia a2000.icd=1 a2000.vram=1

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cat >"$work/icd.log" <<'LOG'
deviceID = 0x2531
driverID = DRIVER_ID_NVIDIA_PROPRIETARY
LOG
cat >"$work/icd-trace.log" <<'LOG'
104 openat(AT_FDCWD</>, "/usr/lib/libGLX_nvidia.so.0", O_RDONLY|O_CLOEXEC) = 3</usr/lib/libGLX_nvidia.so.0>
104 ioctl(4</dev/nvidiactl<char 195:255>>, _IOC(_IOC_READ|_IOC_WRITE, 0x46, 0xd2, 0x8), 0x1) = 0
LOG
icd_checks "$work/icd.log" "$work/icd-trace.log" >/dev/null
sed 's@nvidiactl@dri/renderD128@' "$work/icd-trace.log" >"$work/drm.log"
icd_checks "$work/icd.log" "$work/drm.log" >/dev/null
sed 's/NVIDIA_PROPRIETARY/MESA_NVK/' "$work/icd.log" >"$work/wrong.log"
reject icd_checks "$work/wrong.log" "$work/icd-trace.log" >/dev/null
sed 's/0x2531/0x2684/' "$work/icd.log" >"$work/wrong.log"
reject icd_checks "$work/wrong.log" "$work/icd-trace.log" >/dev/null
for edit in 's@/dev/nvidiactl@/dev/null@' 's/= 3</= -1</' '/ioctl/d'; do
    sed "$edit" "$work/icd-trace.log" >"$work/wrong.log"
    reject icd_checks "$work/icd.log" "$work/wrong.log" >/dev/null
done
options a2000.driver=nouveau a2000.seconds=1
mkdir -p "$work"/{card0,card3,card3-DP-1}/device
echo 0x8086 >"$work/card0/device/vendor"
echo 0x10de >"$work/card3/device/vendor"
echo 0x2531 >"$work/card3/device/device"
ln -s /drivers/nova-core "$work/card3/device/driver"
reject find_card "$work"
ln -sfn /drivers/nouveau "$work/card3/device/driver"
find_card "$work"
[[ $card == card3 ]]
options a2000.driver=nvidia
[[ -z $diagnostic ]]
options a2000.driver=nvidia a2000.vram=1
[[ $diagnostic == vram ]]
reject find_card "$work"
ln -sfn /drivers/nvidia "$work/card3/device/driver"
find_card "$work"
[[ $card == card3 ]]
options a2000.driver=nouveau
ln -sfn /drivers/nouveau "$work/card3/device/driver"
ln -s card3 "$work/card4"
reject find_card "$work"
unlink "$work/card4"
echo 0x2684 >"$work/card3/device/device"
reject find_card "$work"

options a2000.driver=nova-kms a2000.seconds=90
[[ $driver == nova-kms && $duration == 90 ]]
pci=$work/0000:01:00.0
aux=$pci/nova-core.nova-drm.0
render=$work/renderD128
mkdir -p "$aux" "$render" "$work/card1"
echo 0x10de >"$pci/vendor"
echo 0x2531 >"$pci/device"
ln -s /drivers/nova-core "$pci/driver"
ln -s /drivers/nova-drm.nova-drm "$aux/driver"
ln -s "$pci" "$work/card1/device"
ln -s "$pci" "$render/device"
find_card "$work"
[[ $card == card1 && $card_pci == 0000:01:00.0 ]]
ln -sfn "$aux" "$render/device"
reject find_card "$work"
ln -sfn "$pci" "$render/device"
ln -sfn /drivers/nouveau "$pci/driver"
reject find_card "$work"
ln -sfn /drivers/nova-core "$pci/driver"
ln -sfn /drivers/unrelated "$aux/driver"
reject find_card "$work"
ln -sfn /drivers/nova-drm.nova-drm "$aux/driver"
echo 0x2684 >"$pci/device"
reject find_card "$work"

cat >"$work/good" <<'LOG'
NVIDIA (Chipset: ga106, Architecture: Ampere, Revision: 1)
interrupt self-test: passed, subtree 0, 2 deliveries
GPU name: NVIDIA RTX A2000
PRAMIN: self-tests passed
MM: All self-tests PASSED
LOG
nova_checks "$work/good" >/dev/null
for index in {1..5}; do
    sed "${index}d" "$work/good" >"$work/bad"
    reject nova_checks "$work/bad" >/dev/null
done
for error in 'MM: Self-tests FAILED' 'PRAMIN: skipping self-tests' 'MM: Self-test SKIPPED'; do
    { cat "$work/good"; echo "$error"; } >"$work/bad"
    reject nova_checks "$work/bad" >/dev/null
done

evidence=$work
card=card1
card_pci=0000:01:00.0
log=$work/gpu-memory.log
dev=$work/sys/class/drm/card1/device
debug=$work/sys/kernel/debug/dri/1
mkdir -p "$dev" "$debug" "$work"/proc/{11,12}/{fd,fdinfo}
printf 'wineserver\n' >"$work/proc/11/comm"
printf 'GameThread\n' >"$work/proc/12/comm"
ln -s /dev/ntsync "$work/proc/12/fd/7"
reject wine_sync_device "$work/proc"
ln -s /dev/ntsync "$work/proc/11/fd/7"
wine_sync_device "$work/proc" | grep -q ' -> /dev/ntsync$'
mkdir -p "$work/proc/12/task"/{12,13}
printf '12 (name with spaces) R 1\n' >"$work/proc/12/task/12/stat"
printf '100 200 3\n' >"$work/proc/12/task/12/schedstat"
[[ $(sample_threads "$work/proc/12") == '100 200 3 12 (name with spaces) R 1' ]]
driver=nouveau
sample_memory 6 "$work"
[[ ! -e $work/guest-memory.log ]]
printf 'MemTotal: 1048576 kB\nAnonHugePages: 32768 kB\n' >"$work/proc/meminfo"
[[ $(<"$log") == 'sample=6 driver=nouveau drm_clients=0 drm_measured=0 unavailable' ]]
echo 98765 >"$dev/mem_info_vram_used"
echo 123456 >"$debug/mem_info_vram_total"
for pid in 11 12; do
    ln -s /dev/dri/renderD128 "$work/proc/$pid/fd/8"
    printf 'drm-driver: nouveau\ndrm-pdev: %s\ndrm-client-id: 12\ndrm-resident-VRAM: 2 MiB\ndrm-memory-vram: 1 KiB\n' \
        "$card_pci" >"$work/proc/$pid/fdinfo/8"
done
ln -s /dev/dri/card1 "$work/proc/11/fd/9"
printf 'drm-driver: nouveau\ndrm-client-id: 42\ndrm-resident-vram: 1 KiB\ndrm-total-memory: 45\ndrm-shared-secret: 1234\n' >"$work/proc/11/fdinfo/9"
ln -s /dev/dri/renderD129 "$work/proc/12/fd/9"
printf 'drm-driver: nouveau\ndrm-pdev: 0000:02:00.0\ndrm-client-id: 52\ndrm-resident-vram: 1 MiB\n' >"$work/proc/12/fdinfo/9"
sample_memory 10 "$work"
[[ $(<"$work/guest-memory.log") == 'sample=10 anon_huge_kib=32768' ]]
[[ $(tail -1 "$log") == 'sample=10 driver=nouveau drm_clients=2 drm_measured=2 debugfs_vram_total_bytes=123456 drm_resident_vram_bytes=2098176 drm_total_memory_bytes=45 sysfs_vram_used_bytes=98765' ]]
driver=nova-kms
printf 'drm-driver: nova-drm\ndrm-client-id: 1\ndrm-resident-vram: 0 KiB\n' >"$work/proc/11/fdinfo/9"
sample_memory 20 "$work"
[[ $(tail -1 "$log") == 'sample=20 driver=nova-kms drm_clients=1 drm_measured=1 '*"drm_resident_vram_bytes=0 "* ]]
driver=nvidia
printf '%s\n' '#!/bin/bash' '[[ $* == "--id=0000:01:00.0 --query-gpu=memory.used,memory.total --format=csv,noheader,nounits" ]] && echo "$SMI"' >"$work/nvidia-smi"
chmod +x "$work/nvidia-smi"
PATH="$work:$PATH" SMI='3456, 6144' sample_memory 30 "$work"
[[ $(tail -1 "$log") == 'sample=30 driver=nvidia smi_used_mib=3456 smi_total_mib=6144' ]]
PATH="$work:$PATH" SMI='[N/A], 6144' sample_memory 40 "$work"
[[ $(tail -1 "$log") == 'sample=40 driver=nvidia unavailable' ]]

alloc='0024:err:vkd3d-proton:vkd3d_allocate_device_memory: Failed to allocate device memory (size 134217728, type_flags 0x6, type_mask 0x38).'
reporter='00dc:trace:loaddll:build_module Loaded L"SymSrv.dll" at 00006FFFED250000: native'
reject cyberpunk_memory_crash <(printf '%s\n' "$reporter" "$alloc")
reject cyberpunk_memory_crash <(printf '%s\n' "$alloc")
cyberpunk_memory_crash <(printf '%s\n' "$alloc" "$reporter")
cyberpunk_memory_crash <(printf '%s\n' 'err:vkd3d-proton:d3d12_resource_create_committed: Failed to bind image memory, vr -2.' "$reporter")
for target in nvidia nova-kms; do
    (
        driver=$target
        output=DP-2
        connector=$work
        evidence=$work
        as_guest=()
        echo enabled >"$connector/enabled"
        timeout() {
            case "$*" in
                '5 swaymsg -q output * disable') echo disabled >"$connector/enabled" ;;
                '3 swaymsg -q exit') cat "$connector/enabled" >"$work/order-$driver" ;;
                *) return 1 ;;
            esac
        }
        true &
        sway_pid=$!
        stop_sway
        [[ $(<"$work/order-$driver") == disabled && -z $sway_pid ]]
    )
done
echo 'guest checks passed'
