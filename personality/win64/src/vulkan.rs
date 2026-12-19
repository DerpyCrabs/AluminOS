use crate::{abi::dispatch_enum, derpl_ffi::abi_dispatch as ffi};
use alloc::{string::String, vec, vec::Vec};

pub use ffi::{WabiSurface, WabiWindow, wabi_vk_surface_instance as surface_instance};

pub const VK_KHR_WIN32_SURFACE_NAME: &str = "VK_KHR_win32_surface";
pub const VK_KHR_SURFACE_NAME: &str = "VK_KHR_surface";
pub const VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR: u32 = 1000009000;
#[repr(C)]
pub struct VkExtensionProperties {
    pub extension_name: [u8; 256],
    pub spec_version: u32,
}
const _: () = assert!(core::mem::size_of::<VkExtensionProperties>() == 260);
#[repr(C)]
pub struct VkWin32SurfaceCreateInfoKHR {
    pub s_type: u32,
    pub _pad: u32,
    pub p_next: u64,
    pub flags: u32,
    pub _pad2: u32,
    pub hinstance: u64,
    pub hwnd: u64,
}

impl VkWin32SurfaceCreateInfoKHR {
    pub fn new(p_next: u64, flags: u32, hinstance: u64, hwnd: u64) -> Self {
        let mut info = ffi::WabiCreateInfo::default();
        ffi::wabi_vk_create_info(p_next, flags, hinstance, hwnd, &mut info);
        Self {
            s_type: info.s_type,
            _pad: info.pad,
            p_next: info.next,
            flags: info.flags,
            _pad2: info.pad2,
            hinstance: info.hinstance,
            hwnd: info.hwnd,
        }
    }

    pub fn native_id(&self, windows: &[WabiWindow]) -> u64 {
        let info = ffi::WabiCreateInfo {
            s_type: self.s_type,
            pad: self._pad,
            next: self.p_next,
            flags: self.flags,
            pad2: self._pad2,
            hinstance: self.hinstance,
            hwnd: self.hwnd,
        };
        ffi::wabi_vk_native_id(info, windows)
    }
}

pub fn make_extension_properties(name: &str, spec_version: u32) -> VkExtensionProperties {
    let mut properties = ffi::WabiProperties {
        name: [0; 256],
        spec_version: 0,
    };
    ffi::wabi_vk_properties(name.as_bytes(), spec_version, &mut properties);
    VkExtensionProperties {
        extension_name: properties.name,
        spec_version: properties.spec_version,
    }
}

fn extension_names(
    requested: &[&str],
    available: &[&str],
    select: impl FnOnce(&[u8], &[usize], &mut [usize]) -> usize,
) -> Vec<String> {
    let names = requested.iter().chain(available);
    let mut bytes = Vec::with_capacity(names.clone().map(|name| name.len()).sum());
    let mut ends = Vec::with_capacity(requested.len() + available.len());
    for name in names {
        bytes.extend_from_slice(name.as_bytes());
        ends.push(bytes.len());
    }
    let mut indices = vec![0; ends.len()];
    let count = select(&bytes, &ends, &mut indices);
    indices[..count]
        .iter()
        .map(|&index| {
            let name = if index == ends.len() {
                VK_KHR_SURFACE_NAME
            } else if index < requested.len() {
                requested[index]
            } else {
                available[index - requested.len()]
            };
            String::from(name)
        })
        .collect()
}

pub fn rewrite_instance_extensions(requested: &[&str]) -> Vec<String> {
    extension_names(requested, &[], ffi::wabi_vk_rewrite_instance)
}

pub fn merge_shared_instance_extensions(requested: &[&str], available: &[&str]) -> Vec<String> {
    extension_names(requested, available, |bytes, ends, dst| {
        ffi::wabi_vk_merge_instance(bytes, ends, requested.len(), dst)
    })
}

pub fn merge_shared_device_extensions(requested: &[&str], available: &[&str]) -> Vec<String> {
    extension_names(requested, available, |bytes, ends, dst| {
        ffi::wabi_vk_merge_device(bytes, ends, requested.len(), dst)
    })
}

/// Extension feature structs (`(extension_name, VkStructureType)`) queried via
/// `vkGetPhysicalDeviceFeatures2` and chained into the shared `VkDeviceCreateInfo`
/// whenever the corresponding extension is enabled. Core 1.1/1.2/1.3 features
/// are queried via `VkPhysicalDeviceVulkan1{1,2,3}Features` separately.
pub const SHARED_DEVICE_FEATURE_EXTS: &[(&str, u32)] = &[
    ("VK_EXT_descriptor_buffer", 1000316000),
    ("VK_EXT_extended_dynamic_state", 1000267000),
    ("VK_EXT_extended_dynamic_state2", 1000377000),
    ("VK_EXT_extended_dynamic_state3", 1000455002),
    ("VK_EXT_robustness2", 1000286000),
    ("VK_EXT_transform_feedback", 1000028000),
    ("VK_EXT_custom_border_color", 1000287002),
    ("VK_EXT_depth_clip_enable", 1000102000),
    ("VK_EXT_depth_clip_control", 1000355000),
    ("VK_EXT_mutable_descriptor_type", 1000351000),
    ("VK_EXT_vertex_input_dynamic_state", 1000352000),
    ("VK_EXT_color_write_enable", 1000381000),
    ("VK_EXT_fragment_shader_interlock", 1000251000),
    ("VK_EXT_line_rasterization", 1000259000),
    ("VK_EXT_provoking_vertex", 1000254000),
    ("VK_EXT_shader_atomic_float", 1000260000),
    ("VK_EXT_shader_atomic_float2", 1000273000),
    ("VK_KHR_maintenance5", 1000470000),
    ("VK_KHR_maintenance6", 1000545000),
    ("VK_EXT_image_2d_view_of_3d", 1000393000),
    ("VK_EXT_image_sliced_view_of_3d", 1000418000),
    ("VK_EXT_image_view_min_lod", 1000391000),
    ("VK_EXT_attachment_feedback_loop_layout", 1000339000),
    ("VK_EXT_attachment_feedback_loop_dynamic_state", 1000524000),
    ("VK_EXT_dynamic_rendering_unused_attachments", 1000499000),
    ("VK_EXT_graphics_pipeline_library", 1000320000),
    ("VK_EXT_mesh_shader", 1000328000),
    ("VK_KHR_compute_shader_derivatives", 1000201000),
    ("VK_KHR_shader_clock", 1000181000),
    ("VK_EXT_index_type_uint8", 1000265000),
    ("VK_EXT_vertex_attribute_divisor", 1000190002),
    ("VK_KHR_present_id", 1000294000),
    ("VK_KHR_present_wait", 1000248000),
    ("VK_EXT_shader_module_identifier", 1000462000),
    ("VK_EXT_non_seamless_cube_map", 1000422000),
    ("VK_EXT_border_color_swizzle", 1000411001),
    ("VK_EXT_legacy_vertex_attributes", 1000495000),
    ("VK_KHR_acceleration_structure", 1000150013),
    ("VK_KHR_ray_query", 1000348013),
    ("VK_KHR_ray_tracing_pipeline", 1000347000),
    ("VK_KHR_ray_tracing_maintenance1", 1000386000),
    ("VK_KHR_fragment_shading_rate", 1000226001),
    ("VK_EXT_swapchain_maintenance1", 1000275000),
    ("VK_EXT_memory_priority", 1000238000),
    ("VK_EXT_pageable_device_local_memory", 1000412000),
    ("VK_EXT_multi_draw", 1000392000),
];

dispatch_enum! {
    pub enum VulkanSpecial {
        GetInstanceProcAddr,
        GetDeviceProcAddr,
        CreateInstance,
        DestroyInstance,
        CreateDevice,
        DestroyDevice,
        EnumerateInstanceExtensionProperties,
        CreateWin32SurfaceKhr,
        DestroySurfaceKhr,
        CreateSwapchainKhr,
        DestroySwapchainKhr,
        GetPhysicalDeviceWin32PresentationSupportKhr,
        CmdSetLineWidth,
        CmdSetDepthBias,
        CmdSetBlendConstants,
        CmdSetDepthBounds,
        CmdSetMinSampleShading,
        CmdSetExtraPrimitiveOverestimationSizeExt,
        SetDeviceMemoryPriorityExt,
        QueueSubmit,
        QueueSubmit2,
        QueuePresentKhr,
        QueueWaitIdle,
        QueueBindSparse,
        DeviceWaitIdle,
    }
}

pub fn classify_vulkan_proc(name: &str) -> Option<VulkanSpecial> {
    VulkanSpecial::from_id(ffi::wabi_vk_special(name.as_bytes()))
}

/// Integer/pointer argument count for Win64 to SysV Vulkan thunks.
pub fn vulkan_int_arity(name: &str) -> u8 {
    ffi::wabi_vk_int_arity(name.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_feature_and_surface_constants_match_dispatch() {
        let mut buf = [0; 256];
        assert_eq!(
            ffi::wabi_vk_feature_count(),
            SHARED_DEVICE_FEATURE_EXTS.len()
        );
        for (index, &(name, ty)) in SHARED_DEVICE_FEATURE_EXTS.iter().enumerate() {
            let len = ffi::wabi_vk_feature_name(index, &mut buf);
            assert_eq!(&buf[..len], name.as_bytes());
            assert_eq!(ffi::wabi_vk_feature_type(name.as_bytes()), ty);
        }
        for (win32, name) in [
            (true, VK_KHR_WIN32_SURFACE_NAME),
            (false, VK_KHR_SURFACE_NAME),
        ] {
            let len = ffi::wabi_vk_surface_name(win32, &mut buf);
            assert_eq!(&buf[..len], name.as_bytes());
        }
    }

    #[test]
    fn surface_handles_keep_full_width_and_resolve_ownership() {
        let hwnd = 0x1_0000_0002;
        let info = VkWin32SurfaceCreateInfoKHR::new(0x1000, 7, 0x2000, hwnd);
        assert_eq!(info.s_type, VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR);
        assert_eq!(
            (info.p_next, info.flags, info.hinstance, info.hwnd),
            (0x1000, 7, 0x2000, hwnd)
        );
        assert_eq!(info.native_id(&[]), 0);
        let windows = [
            WabiWindow {
                hwnd: 2,
                native_id: 3,
            },
            WabiWindow { hwnd, native_id: 4 },
        ];
        assert_eq!(info.native_id(&windows), 4);
        let bindings = [WabiSurface {
            instance: 5,
            surface: 6,
            native_id: 4,
        }];
        assert_eq!(surface_instance(0, 6, 8, &bindings), 5);
        assert_eq!(surface_instance(7, 6, 8, &bindings), 7);
        assert_eq!(surface_instance(0, 9, 8, &bindings), 8);
        assert_eq!(surface_instance(7, 0, 8, &bindings), 0);
    }

    #[test]
    fn extension_indices_span_both_lists_and_the_added_surface() {
        assert!(rewrite_instance_extensions(&[]).is_empty());
        assert_eq!(
            merge_shared_instance_extensions(
                &["a", "a", VK_KHR_WIN32_SURFACE_NAME],
                &[VK_KHR_SURFACE_NAME, "a", "b", "b"],
            ),
            ["a", "a", VK_KHR_SURFACE_NAME, "b"]
        );
        assert_eq!(
            merge_shared_device_extensions(
                &["a", "a"],
                &[
                    "VK_KHR_maintenance1",
                    "VK_KHR_swapchain",
                    "VK_KHR_swapchain"
                ],
            ),
            ["a", "VK_KHR_swapchain", "VK_KHR_maintenance1"]
        );
    }

    #[test]
    fn shared_queue_and_device_wait_procs_classify_for_serialization() {
        assert_eq!(
            classify_vulkan_proc("vkQueueSubmit"),
            Some(VulkanSpecial::QueueSubmit)
        );
        assert_eq!(
            classify_vulkan_proc("vkQueueSubmit2"),
            Some(VulkanSpecial::QueueSubmit2)
        );
        assert_eq!(
            classify_vulkan_proc("vkQueueSubmit2KHR"),
            Some(VulkanSpecial::QueueSubmit2)
        );
        assert_eq!(
            classify_vulkan_proc("vkQueuePresentKHR"),
            Some(VulkanSpecial::QueuePresentKhr)
        );
        assert_eq!(
            classify_vulkan_proc("vkQueueWaitIdle"),
            Some(VulkanSpecial::QueueWaitIdle)
        );
        assert_eq!(
            classify_vulkan_proc("vkQueueBindSparse"),
            Some(VulkanSpecial::QueueBindSparse)
        );
        assert_eq!(
            classify_vulkan_proc("vkDeviceWaitIdle"),
            Some(VulkanSpecial::DeviceWaitIdle)
        );
    }

    #[test]
    fn vulkan_raytracing_and_barrier_arities_do_not_truncate_args() {
        assert_eq!(vulkan_int_arity("vkCmdTraceRaysKHR"), 9);
        assert_eq!(vulkan_int_arity("vkCmdTraceRaysNV"), 12);
        assert_eq!(vulkan_int_arity("vkCmdBuildAccelerationStructureNV"), 9);
        assert_eq!(vulkan_int_arity("vkCmdPipelineBarrier"), 10);
        assert_eq!(vulkan_int_arity("vkCmdWaitEvents"), 11);
    }

    #[test]
    fn shared_instance_and_device_extensions_merge_superset_safely() {
        let inst = merge_shared_instance_extensions(
            &[],
            &[
                "VK_KHR_surface",
                "VK_KHR_get_surface_capabilities2",
                "VK_EXT_debug_report",
            ],
        );
        assert!(inst.iter().any(|s| s == "VK_KHR_surface"));
        assert!(inst.iter().any(|s| s == "VK_KHR_get_surface_capabilities2"));
        assert!(!inst.iter().any(|s| s == "VK_EXT_debug_report"));

        let dev = merge_shared_device_extensions(
            &["VK_KHR_swapchain"],
            &[
                "VK_KHR_swapchain",
                "VK_EXT_descriptor_buffer",
                "VK_KHR_buffer_device_address",
                "VK_EXT_unknown_vendor_thing",
            ],
        );
        assert!(dev.iter().any(|s| s == "VK_EXT_descriptor_buffer"));
        assert!(dev.iter().any(|s| s == "VK_KHR_buffer_device_address"));
        assert!(!dev.iter().any(|s| s == "VK_EXT_unknown_vendor_thing"));

        let bda_conflict = merge_shared_device_extensions(
            &["VK_EXT_buffer_device_address"],
            &["VK_KHR_buffer_device_address", "VK_EXT_descriptor_buffer"],
        );
        assert!(
            !bda_conflict
                .iter()
                .any(|s| s == "VK_KHR_buffer_device_address")
        );
        assert!(bda_conflict.iter().any(|s| s == "VK_EXT_descriptor_buffer"));
    }
}
