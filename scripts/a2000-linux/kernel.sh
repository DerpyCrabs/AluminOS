#!/usr/bin/env bash
# Build the Rust guest kernel entirely in the Mind user's workspace.
set -euo pipefail
export RUSTUP_TOOLCHAIN=nightly-2026-10-26
"$(dirname "$0")/firmware.sh"
driver=$(realpath "$(dirname "$0")/../../drivers/linux-a2000")
work=$HOME/Projects/a2000-linux
revision=5c47761b404470f779cf524b06adf402d7754fe2
mkdir -p "$work"
cd "$work"
if [[ ! -d linux ]]; then
    git init linux
    git -C linux fetch --depth=1 https://github.com/torvalds/linux.git "$revision"
    git -C linux checkout --detach FETCH_HEAD
fi
[[ $(git -C linux rev-parse HEAD) == "$revision" ]]
cp "$driver/nova.patch" candidate.patch
if ! cmp -s candidate.patch applied.patch; then
    if [[ -f applied.patch ]]; then
        git -C linux apply -R "$work/applied.patch"
    fi
    git -C linux apply "$work/candidate.patch" || {
        if [[ -f applied.patch ]]; then git -C linux apply "$work/applied.patch"; fi
        exit 1
    }
    mv candidate.patch applied.patch
fi
git -C linux apply --reverse --check "$work/applied.patch"
for src in kms.rs bar_file.rs rm.rs rm_import.rs rm_chr.rs rm_uvm.rs rm_uvm_file.rs rm_hmm.rs rm_modeset.rs rm_semsurf.rs rm_abi.rs rm_dma.rs rm_channel.rs rm_event.rs rm_fifo.rs rm_map.rs rm_heap.rs rm_bus.rs rm_ctrl.rs rm_fb.rs rm_gr.rs rm_caps.rs rm_client.rs rm_query.rs rm_system.rs; do
    dst=linux/drivers/gpu/drm/nova/$src
    cmp -s "$driver/$src" "$dst" || cp "$driver/$src" "$dst"
done
dest=linux/drivers/gpu/nova-core/gsp
irq="$dest/../irq/rm_nonstall.rs"
cmp -s "$driver/rm_nonstall.rs" "$irq" || cp "$driver/rm_nonstall.rs" "$irq"
mkdir -p "$dest/display" "$dest/r615"
# Share the checked AluminOS container parsers, excluding only the
# freestanding include_bytes! wrappers. Nova uses request_firmware.
for parser in gsp firmware; do
    out=gsp_image
    if [[ $parser == firmware ]]; then out=booter_image; fi
    sed '/^#\[cfg(not(test))\]/,$d' "$driver/../../kernel/src/nvidia/nvidia_$parser.rs" >"$work/$out.rs"
    cmp -s "$work/$out.rs" "$dest/r615/$out.rs" || cp "$work/$out.rs" "$dest/r615/$out.rs"
done
vm=$driver/../../kernel/src/nvidia/nvidia_gpu_vm.rs
cmp -s "$vm" "$dest/display/gpu_vm.rs" || cp "$vm" "$dest/display/gpu_vm.rs"
video=$driver/../../kernel/src/nvidia/nvidia_video.rs
cmp -s "$video" "$dest/display/nvidia_video.rs" || cp "$video" "$dest/display/nvidia_video.rs"
for src in fault_slot.rs rm_fault.rs local.rs hwmon.rs display/video_channel.rs r615.rs r615/r615_wire.rs r615/rm_notify.rs r615/r615_args.rs r615/r615_falcon.rs display.rs display/rm_bus.rs display/rm_ctrl.rs display/rm_fb.rs display/rm_gr.rs display/rm_query.rs display/rm_pte.rs display/rm_promote.rs display/rm_fifo.rs display/render_info.rs display/compute_channel.rs display/gr_channel.rs display/gr_memory.rs display/copy.rs display/direct.rs display/ce_probe.rs display/outputs.rs display/edid.rs display/channel.rs display/core_dma.rs display/instance.rs display/live_vm.rs display/modes.rs display/scanout.rs display/imp.rs display/route.rs display/present.rs; do
    cmp -s "$driver/${src##*/}" "$dest/$src" || cp "$driver/${src##*/}" "$dest/$src"
done
bindgen=$(command -v bindgen || echo "$HOME/Projects/AluminOS-build/target/mesa/host-tools/bin/bindgen")
build=(make -C linux O="$work/build" LLVM=1 KCFLAGS=-O3 BINDGEN="$bindgen" -j"${JOBS:-12}")
"${build[@]}" rustavailable
"${build[@]}" x86_64_defconfig
config=(linux/scripts/config --file build/.config)
for key in DRM_I915 DRM_XE DRM_AMDGPU DRM_RADEON DRM_NOUVEAU DRM_VIRTIO_GPU DRM_QXL DRM_BOCHS DRM_VMWGFX DRM_SIMPLEDRM SOUND WLAN WIRELESS NET_VENDOR_INTEL NET_VENDOR_REALTEK NET_VENDOR_BROADCOM ETHERNET SCSI ATA USB_SUPPORT HID_SUPPORT MEDIA_SUPPORT KVM VIRTUALIZATION BT I2C_HID_ACPI PCMCIA SYSTEM_TRUSTED_KEYRING MODULE_SIG DEBUG_INFO_BTF KASAN GCC_PLUGINS WERROR RUST_DEBUG_ASSERTIONS LTO_NONE NO_HZ_FULL PREEMPT TICK_CPU_ACCOUNTING TRANSPARENT_HUGEPAGE_SHMEM_HUGE_NEVER TRANSPARENT_HUGEPAGE_TMPFS_HUGE_NEVER DEBUG_ENTRY DEBUG_STACK_USAGE X86_DEBUG_FPU CGROUP_DEBUG DEBUG_DEVRES RCU_TRACE HZ_1000 SCHED_HRTICK AUDIT SECURITY_SELINUX SLUB_DEBUG BSD_PROCESS_ACCT TASK_DELAY_ACCT TASK_XACCT; do
    config+=(--disable "$key")
done
required=(RUST MODULES PCI PCI_MSI ACPI SUSPEND PM_DEBUG PM_TEST_SUSPEND RTC_CLASS RTC_DRV_CMOS NET UNIX VIRTIO_MENU VIRTIO_PCI VIRTIO_INPUT NET_9P NET_9P_VIRTIO 9P_FS DEVTMPFS TMPFS SYSFS PROC_FS TTY VT SERIAL_8250 SERIAL_8250_CONSOLE EFI EFI_STUB BLK_DEV_INITRD RD_ZSTD INPUT INPUT_EVDEV DEBUG_FS MAGIC_SYSRQ DRM DRM_FBDEV_EMULATION FB_DEVICE FRAMEBUFFER_CONSOLE NOVA_CORE_SELFTESTS RUST_DRM_GEM_SHMEM_HELPER HMM_MIRROR MEMORY_HOTPLUG MEMORY_HOTREMOVE ZONE_DEVICE DEVICE_PRIVATE)
# Match the reference CachyOS kernel's memory, codegen, reclaim and KVM
# paravirt settings in this VM (keeping all CPU mitigations enabled).
required+=(TRANSPARENT_HUGEPAGE TRANSPARENT_HUGEPAGE_ALWAYS TRANSPARENT_HUGEPAGE_SHMEM_HUGE_ADVISE TRANSPARENT_HUGEPAGE_TMPFS_HUGE_ADVISE PERSISTENT_HUGE_ZERO_FOLIO LRU_GEN LRU_GEN_ENABLED LRU_GEN_WALKS_MMU X86_NATIVE_CPU X86_POSTED_MSI LTO_CLANG_THIN IRQ_TIME_ACCOUNTING NO_HZ_IDLE HZ_250 PREEMPT_LAZY PARAVIRT_SPINLOCKS PARAVIRT_TIME_ACCOUNTING SCHED_AUTOGROUP)
for key in "${required[@]}" DYNAMIC_DEBUG HYPERVISOR_GUEST KVM_GUEST; do
    config+=(--enable "$key")
done
"${config[@]}" --module NOVA_CORE --module DRM_NOVA --module NTSYNC --module DRM_VGEM
"${build[@]}" olddefconfig
for key in "${required[@]}"; do
    grep -qx "CONFIG_${key}=y" build/.config || { echo "Missing CONFIG_$key"; exit 1; }
done
grep -qx 'CONFIG_NOVA_CORE=m' build/.config
grep -qx 'CONFIG_DRM_NOVA=m' build/.config
grep -qx 'CONFIG_NTSYNC=m' build/.config
! grep -q '^CONFIG_DRM_NOUVEAU=' build/.config || exit 1
"${build[@]}" bzImage modules
"${build[@]}" INSTALL_MOD_PATH="$work/modules" modules_install
