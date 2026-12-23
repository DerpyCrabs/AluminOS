// SPDX-License-Identifier: MIT
//! Discovery and synchronous GR, NVDEC and COPY submission for the Nova NVKMD backend.
//! Compile against the exact Mesa, libdrm and Nova headers used for the guest.
//! GR and NVDEC submit Mesa command ranges and the calling device's live VA mappings.

#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    non_snake_case
)]
mod abi {
    include!(env!("NOVA_BINDINGS"));
}

mod nvk_device;
mod nvk_va;
mod transfer;
use abi::*;
use std::ffi::{CStr, OsStr};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::ptr;

#[repr(C)]
struct Physical {
    base: nvkmd_pdev,
    render: File,
    ioctl_base: u32,
    sync_type: vk_sync_type,
    sync: [*const vk_sync_type; 2],
}

extern "C" fn destroy(base: *mut nvkmd_pdev) {
    // SAFETY: Mesa returns the first field of exactly one allocation from
    // nvkmd_nova_try_create_pdev after releasing the last reference.
    unsafe { drop(Box::from_raw(base.cast::<Physical>())) };
}

extern "C" fn no_primary(_: *mut nvkmd_pdev) -> i32 {
    -1
}

static OPS: nvkmd_pdev_ops = nvkmd_pdev_ops {
    destroy: Some(destroy),
    get_vram_used: None,
    get_drm_primary_fd: Some(no_primary),
    create_dev: Some(nvk_device::create),
};

/// Shift a DRM private ioctl command number by `base` (`0` for native
/// `nova-drm`, `0x40` when `nova_drm` runs with `rm_compat=1|2`).
pub(crate) fn ioctl_cmd(cmd: u32, base: u32) -> Option<u64> {
    let nr = cmd & 0xff;
    let shifted = nr.checked_add(base)?;
    if shifted > 0xff {
        return None;
    }
    Some(u64::from((cmd & !0xff) | shifted))
}

fn detect_ioctl_base(file: &File) -> Option<u32> {
    // SAFETY: libdrm returns an owned version or null. Read the name only
    // while the allocation is live, then pair it with drmFreeVersion.
    let mode = unsafe {
        let version = drmGetVersion(file.as_raw_fd());
        if version.is_null() {
            return None;
        }
        let kind = if (*version).name.is_null() {
            None
        } else {
            match CStr::from_ptr((*version).name).to_bytes() {
                b"nova-drm" => Some(0u32),
                b"nvidia-drm" => Some(0x40u32),
                _ => None,
            }
        };
        drmFreeVersion(version);
        kind
    }?;
    if mode == 0x40 {
        // Distinguish Nova in rm_compat mode from NVIDIA's nvidia-drm, which
        // does not implement Nova's shifted INFO ioctl at DRM_COMMAND_BASE+0x40.
        // Word 0 = architecture (0x17 Ampere), word 1 = chipid (0x176 GA106).
        let mut gpu = [0u32; size_of::<drm_nova_info_gpu>() / 4];
        read_info(file, 0x40, DRM_NOVA_INFO_GPU, &mut gpu)?;
        if gpu[0] != 0x17 || gpu[1] != 0x176 {
            return None;
        }
    }
    Some(mode)
}

fn read_info(file: &File, ioctl_base: u32, id: u32, bytes: &mut [u32]) -> Option<()> {
    let len = u32::try_from(size_of_val(bytes)).ok()?;
    let cmd = ioctl_cmd(DRM_IOCTL_NOVA_INFO, ioctl_base)?;
    let mut request = drm_nova_info {
        id,
        size: len,
        data: bytes.as_mut_ptr() as u64,
    };
    // SAFETY: Both request and storage remain live until this synchronous
    // ioctl returns. The input capacity is exactly the output slice length.
    let status = unsafe {
        drmIoctl(
            file.as_raw_fd(),
            cmd,
            ptr::from_mut(&mut request).cast(),
        )
    };
    (status == 0 && request.size == len).then_some(())
}

// The render inventory contains the class ID only. Engine bits come from
// GET_CLASS_ENGINE on the actual Nova channel, never from this field.
const GA106_NVDEC: u16 = 0xc7b0;

fn video_class(reported: u32) -> Option<u16> {
    (reported == u32::from(GA106_NVDEC)).then_some(GA106_NVDEC)
}

// The pinned NVK initializer only appends a C5B0 ENGINE_SW SET_OBJECT.
// Nova has no software object table. It binds C7B0 on subchannel 4 with
// RM's per-channel classEngineID before the initial WFI, and again in
// every completion tail. Leave the Mesa push untouched so no SW method
// can overwrite that binding. Only the queue initializer is redirected.
#[no_mangle]
pub extern "C" fn nvkmd_nova_video_state(
    queue: *mut std::ffi::c_void,
    push: *mut std::ffi::c_void,
) -> VkResult {
    if queue.is_null() || push.is_null() {
        return VkResult_VK_ERROR_INITIALIZATION_FAILED;
    }
    VkResult_VK_SUCCESS
}

fn properties(
    file: &File,
    ioctl_base: u32,
    bus: _drmPciBusInfo,
    pci: _drmPciDeviceInfo,
) -> Option<nv_device_info> {
    let mut gpu = [0u32; size_of::<drm_nova_info_gpu>() / 4];
    let mut render = [0u32; size_of::<drm_nova_info_render>() / 4];
    read_info(file, ioctl_base, DRM_NOVA_INFO_GPU, &mut gpu)?;
    read_info(file, ioctl_base, DRM_NOVA_INFO_RENDER, &mut render)?;
    // SAFETY: The generated structs consist entirely of integers. The
    // compile-time size checks in transmute enforce exact byte counts.
    let (gpu, r) = unsafe {
        (
            std::mem::transmute::<_, drm_nova_info_gpu>(gpu),
            std::mem::transmute::<_, drm_nova_info_render>(render),
        )
    };
    if gpu.chipid != 0x176
        || gpu.architecture != 0x17
        || gpu.vram_size == 0
        || r.sm != 86
        || r.cls_eng3d != 0xc797
        || r.cls_compute != 0xc7c0
        || r.cls_gpfifo != 0xc56f
        || r.cls_copy != 0xc7b5
        || r.gpc_count != r.gpc_mask.count_ones()
        || r.gpc_count == 0
        || r.tpc_count != r.tpc_masks.iter().map(|m| m.count_ones()).sum::<u32>()
        || r.sm_count == 0
        || r.sm_count != r.tpc_count.checked_mul(r.sm_per_tpc)?
        || r.max_warps_per_sm == 0
    {
        return None;
    }
    let decoder = video_class(r.cls_nvdec);
    let mut info = nv_device_info {
        type_: nv_device_type_NV_DEVICE_TYPE_DIS,
        device_id: pci.device_id,
        chipset: gpu.chipid.try_into().ok()?,
        device_name: gpu.gpu_name.map(|c| c as i8),
        pci: nv_device_info__bindgen_ty_1 {
            domain: bus.domain,
            bus: bus.bus,
            dev: bus.dev,
            func: bus.func,
            revision_id: pci.revision_id,
        },
        sm: r.sm.try_into().ok()?,
        gpc_count: r.gpc_count.try_into().ok()?,
        tpc_count: r.tpc_count.try_into().ok()?,
        mp_per_tpc: r.sm_per_tpc.try_into().ok()?,
        max_warps_per_mp: r.max_warps_per_sm.try_into().ok()?,
        has_transfer_queue: true,
        has_video: decoder.is_some(),
        cls_vdec: decoder.unwrap_or(0),
        cls_copy: r.cls_copy.try_into().ok()?,
        cls_eng2d: r.cls_eng2d.try_into().ok()?,
        cls_eng3d: r.cls_eng3d.try_into().ok()?,
        cls_m2mf: r.cls_m2mf.try_into().ok()?,
        cls_compute: r.cls_compute.try_into().ok()?,
        cls_gpfifo: r.cls_gpfifo.try_into().ok()?,
        vram_size_B: gpu.vram_size,
        bar_size_B: gpu.vram_bar_size,
        // GA106 SM 8.6 limits, shared with the AluminOS NAK configuration.
        max_blocks_per_mp: 16,
        max_smem_per_wg_kB: 100,
        sm_smem_sizes_kB: [0, 8, 16, 32, 64, 100, 0, 0, 0, 0],
        sm_smem_size_count: 6,
        nc_atom_size_B: 64,
        ..Default::default()
    };
    let mut z = [0u32; 12];
    if read_info(file, ioctl_base, DRM_NOVA_INFO_ZCULL, &mut z).is_some() {
        if !(1..=16).contains(&z[7])
            || z[2] == 0
            || z[8] == 0
            || z[9] == 0
            || z[10] == 0
            || !z[11].is_power_of_two()
        {
            return None;
        }
        info.zcull_info = nv_zcull_device_info {
            width_align_pixels: z[0],
            height_align_pixels: z[1],
            pixel_squares_by_aliquots: z[2],
            aliquot_total: z[3],
            zcull_region_byte_multiplier: z[4],
            zcull_region_header_size: z[5],
            zcull_subregion_header_size: z[6],
            subregion_count: z[7],
            subregion_width_align_pixels: z[8],
            subregion_height_align_pixels: z[9],
            ctxsw_size: z[10],
            ctxsw_align: z[11],
        };
        info.has_zcull_info = true;
        eprintln!(
            "Nova NVK ZCULL regions={} aliquots={} save={}",
            z[7], z[3], z[10]
        );
    }
    if info.device_name[63] != 0 || info.device_name[0] == 0 {
        return None;
    }
    info.chipset_name[..5].copy_from_slice(&(*b"GA106").map(|c| c as i8));
    Some(info)
}

/// # Safety
/// The Mesa factory passes a live libdrm device and a writable output slot.
/// Node paths and tagged bus info are valid until this function returns.
#[no_mangle]
pub unsafe extern "C" fn nvkmd_nova_try_create_pdev(
    device: *mut _drmDevice,
    _: *mut vk_object_base,
    debug: nvk_debug,
    out: *mut *mut nvkmd_pdev,
) -> VkResult {
    let make = || -> Option<Box<Physical>> {
        // SAFETY: Validate the libdrm tag, then copy both PCI structures
        // and the node names before releasing the libdrm borrow.
        let (bus, pci, render, primary) = unsafe {
            let d = device.as_ref()?;
            if d.bustype != DRM_BUS_PCI as i32 || d.nodes.is_null() {
                return None;
            }
            let pci = *d.deviceinfo.pci.as_ref()?;
            if (pci.vendor_id, pci.device_id) != (0x10de, 0x2531) {
                return None;
            }
            let path = |i: u32| {
                if d.available_nodes & (1 << i) == 0 {
                    return None;
                }
                let s = *d.nodes.add(i as usize);
                if s.is_null() {
                    return None;
                }
                Some(OsStr::from_bytes(CStr::from_ptr(s).to_bytes()).to_owned())
            };
            (
                *d.businfo.pci.as_ref()?,
                pci,
                path(DRM_NODE_RENDER)?,
                path(DRM_NODE_PRIMARY),
            )
        };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(render)
            .ok()?;
        let ioctl_base = detect_ioctl_base(&file)?;
        let prime = nvk_device::prime_supported(&file, ioctl_base);
        let mut page = [0];
        let raw = read_info(&file, ioctl_base, DRM_NOVA_INFO_RAW_PAGE, &mut page).is_some()
            && page == [65536];
        let base = nvkmd_pdev {
            ops: &OPS,
            debug_flags: debug,
            dev_info: properties(&file, ioctl_base, bus, pci)?,
            kmd_info: nvkmd_info {
                has_dma_buf: prime,
                has_alloc_tiled: prime || raw,
                has_compression: raw,
                ..Default::default()
            },
            bind_align_B: 4096,
            drm: nvkmd_pdev__bindgen_ty_1 {
                render_dev: file.metadata().ok()?.rdev(),
                primary_dev: primary
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map_or(0, |m| m.rdev()),
            },
            ..Default::default()
        };
        Some(Box::new(Physical {
            base,
            // SAFETY: libdrm has verified this live Nova render fd.
            sync_type: unsafe { vk_drm_syncobj_get_type(file.as_raw_fd()) },
            render: file,
            ioctl_base,
            sync: [ptr::null(); 2],
        }))
    };
    let Some(p) = make() else {
        return VkResult_VK_ERROR_INCOMPATIBLE_DRIVER;
    };
    if p.sync_type.features & 3 != 3 {
        return VkResult_VK_ERROR_INCOMPATIBLE_DRIVER;
    }
    // SAFETY: Create the self-references only after transferring the Box.
    // Mesa keeps this complete allocation alive until destroy.
    let p = Box::into_raw(p);
    unsafe {
        (*p).sync[0] = ptr::addr_of!((*p).sync_type);
        (*p).base.sync_types = ptr::addr_of!((*p).sync).cast();
        out.write(p.cast());
    }
    VkResult_VK_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_cmd_shifts_only_low_nr_byte() {
        let cmd = 0xc010_6440u32; // _IOWR('d', 0x40, 16)
        assert_eq!(ioctl_cmd(cmd, 0), Some(0xc010_6440));
        assert_eq!(ioctl_cmd(cmd, 0x40), Some(0xc010_6480));
        assert_eq!(ioctl_cmd(0xc010_64c0, 0x40), None);
    }

    #[test]
    fn only_a_bare_ga106_decoder_class_enables_video() {
        assert_eq!(video_class(0xc7b0), Some(0xc7b0));
        for id in [0, 0xc5b0, 0xc7b5, 0x5c7b0, 0x1fc7b0, u32::MAX] {
            assert_eq!(video_class(id), None);
        }
    }

    #[test]
    fn keep_the_kernel_binding_without_appending_an_sw_method() {
        let mut queue = 0u32;
        let mut push = [0xaaaau32; 4];
        let q = ptr::from_mut(&mut queue).cast();
        let p = push.as_mut_ptr().cast();
        assert_eq!(nvkmd_nova_video_state(q, p), VkResult_VK_SUCCESS);
        assert_eq!(push, [0xaaaa; 4]);
        assert_ne!(
            nvkmd_nova_video_state(ptr::null_mut(), p),
            VkResult_VK_SUCCESS
        );
        assert_ne!(
            nvkmd_nova_video_state(q, ptr::null_mut()),
            VkResult_VK_SUCCESS
        );
    }
}
