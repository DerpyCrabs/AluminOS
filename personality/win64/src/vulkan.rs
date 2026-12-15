use alloc::{string::String, vec::Vec};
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
pub fn make_extension_properties(name: &str, spec_version: u32) -> VkExtensionProperties {
    let mut extension_name = [0; 256];
    let len = name.len().min(255);
    extension_name[..len].copy_from_slice(&name.as_bytes()[..len]);
    VkExtensionProperties {
        extension_name,
        spec_version,
    }
}
pub fn rewrite_instance_extensions(requested: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = requested
        .iter()
        .copied()
        .filter(|n| *n != VK_KHR_WIN32_SURFACE_NAME)
        .map(String::from)
        .collect();
    if requested.contains(&VK_KHR_WIN32_SURFACE_NAME) && !requested.contains(&VK_KHR_SURFACE_NAME) {
        names.push(VK_KHR_SURFACE_NAME.into());
    }
    names
}

/// Union requested instance extensions (rewritten) with all safe ICD-advertised
/// instance extensions so the shared Win64 VkInstance satisfies later processes
/// (e.g. DXVK / vkd3d-proton after a zero-extension `steamsysinfo.exe` probe).
pub fn merge_shared_instance_extensions(requested: &[&str], available: &[&str]) -> Vec<String> {
    let mut names = rewrite_instance_extensions(requested);
    for &ext in available {
        if ext == VK_KHR_WIN32_SURFACE_NAME || ext.contains("debug_report") {
            continue;
        }
        if !names.iter().any(|n| n == ext) {
            names.push(String::from(ext));
        }
    }
    names
}

const SHARED_DEVICE_EXTENSIONS: &[&str] = &[
    "VK_KHR_swapchain",
    "VK_KHR_swapchain_mutable_format",
    "VK_KHR_maintenance1",
    "VK_KHR_maintenance2",
    "VK_KHR_maintenance3",
    "VK_KHR_maintenance4",
    "VK_KHR_maintenance5",
    "VK_KHR_maintenance6",
    "VK_KHR_create_renderpass2",
    "VK_KHR_depth_stencil_resolve",
    "VK_KHR_dynamic_rendering",
    "VK_KHR_dynamic_rendering_local_read",
    "VK_KHR_synchronization2",
    "VK_KHR_timeline_semaphore",
    "VK_KHR_copy_commands2",
    "VK_KHR_format_feature_flags2",
    "VK_KHR_buffer_device_address",
    "VK_KHR_draw_indirect_count",
    "VK_KHR_image_format_list",
    "VK_KHR_sampler_mirror_clamp_to_edge",
    "VK_KHR_shader_float_controls",
    "VK_KHR_shader_float_controls2",
    "VK_KHR_shader_float16_int8",
    "VK_KHR_8bit_storage",
    "VK_KHR_16bit_storage",
    "VK_KHR_shader_subgroup_extended_types",
    "VK_KHR_shader_subgroup_uniform_control_flow",
    "VK_KHR_shader_subgroup_rotate",
    "VK_KHR_shader_clock",
    "VK_KHR_shader_integer_dot_product",
    "VK_KHR_shader_non_semantic_info",
    "VK_KHR_shader_terminate_invocation",
    "VK_KHR_shader_maximal_reconvergence",
    "VK_KHR_shader_quad_control",
    "VK_KHR_shader_expect_assume",
    "VK_KHR_compute_shader_derivatives",
    "VK_KHR_spirv_1_4",
    "VK_KHR_uniform_buffer_standard_layout",
    "VK_KHR_zero_initialize_workgroup_memory",
    "VK_KHR_vulkan_memory_model",
    "VK_KHR_push_descriptor",
    "VK_KHR_pipeline_library",
    "VK_KHR_present_id",
    "VK_KHR_present_wait",
    "VK_KHR_map_memory2",
    "VK_KHR_load_store_op_none",
    "VK_KHR_line_rasterization",
    "VK_KHR_index_type_uint8",
    "VK_KHR_vertex_attribute_divisor",
    "VK_KHR_calibrated_timestamps",
    "VK_KHR_driver_properties",
    "VK_KHR_get_memory_requirements2",
    "VK_KHR_bind_memory2",
    "VK_KHR_dedicated_allocation",
    "VK_KHR_descriptor_update_template",
    "VK_KHR_sampler_ycbcr_conversion",
    "VK_KHR_storage_buffer_storage_class",
    "VK_KHR_variable_pointers",
    "VK_KHR_relaxed_block_layout",
    "VK_KHR_multiview",
    "VK_KHR_device_group",
    "VK_KHR_external_memory",
    "VK_KHR_external_semaphore",
    "VK_KHR_external_fence",
    "VK_KHR_deferred_host_operations",
    "VK_KHR_acceleration_structure",
    "VK_KHR_ray_query",
    "VK_KHR_ray_tracing_pipeline",
    "VK_KHR_ray_tracing_maintenance1",
    "VK_KHR_pipeline_executable_properties",
    "VK_KHR_fragment_shading_rate",
    "VK_EXT_descriptor_buffer",
    "VK_EXT_descriptor_indexing",
    "VK_EXT_mutable_descriptor_type",
    "VK_VALVE_mutable_descriptor_type",
    "VK_EXT_extended_dynamic_state",
    "VK_EXT_extended_dynamic_state2",
    "VK_EXT_extended_dynamic_state3",
    "VK_EXT_vertex_input_dynamic_state",
    "VK_EXT_color_write_enable",
    "VK_EXT_robustness2",
    "VK_EXT_transform_feedback",
    "VK_EXT_custom_border_color",
    "VK_EXT_depth_clip_enable",
    "VK_EXT_depth_clip_control",
    "VK_EXT_conservative_rasterization",
    "VK_EXT_conditional_rendering",
    "VK_EXT_fragment_shader_interlock",
    "VK_EXT_shader_stencil_export",
    "VK_EXT_shader_viewport_index_layer",
    "VK_EXT_shader_demote_to_helper_invocation",
    "VK_EXT_shader_subgroup_ballot",
    "VK_EXT_shader_subgroup_vote",
    "VK_EXT_shader_atomic_float",
    "VK_EXT_shader_atomic_float2",
    "VK_EXT_shader_image_atomic_int64",
    "VK_EXT_shader_module_identifier",
    "VK_EXT_scalar_block_layout",
    "VK_EXT_inline_uniform_block",
    "VK_EXT_subgroup_size_control",
    "VK_EXT_sampler_filter_minmax",
    "VK_EXT_separate_stencil_usage",
    "VK_EXT_host_query_reset",
    "VK_EXT_4444_formats",
    "VK_EXT_image_robustness",
    "VK_EXT_image_view_min_lod",
    "VK_EXT_image_2d_view_of_3d",
    "VK_EXT_image_sliced_view_of_3d",
    "VK_EXT_line_rasterization",
    "VK_EXT_provoking_vertex",
    "VK_EXT_vertex_attribute_divisor",
    "VK_EXT_index_type_uint8",
    "VK_EXT_primitive_topology_list_restart",
    "VK_EXT_non_seamless_cube_map",
    "VK_EXT_border_color_swizzle",
    "VK_EXT_sample_locations",
    "VK_EXT_calibrated_timestamps",
    "VK_EXT_graphics_pipeline_library",
    "VK_EXT_pipeline_creation_cache_control",
    "VK_EXT_pipeline_creation_feedback",
    "VK_EXT_dynamic_rendering_unused_attachments",
    "VK_EXT_attachment_feedback_loop_layout",
    "VK_EXT_attachment_feedback_loop_dynamic_state",
    "VK_EXT_legacy_vertex_attributes",
    "VK_EXT_memory_priority",
    "VK_EXT_memory_budget",
    "VK_EXT_pageable_device_local_memory",
    "VK_EXT_mesh_shader",
    "VK_EXT_hdr_metadata",
    "VK_EXT_swapchain_maintenance1",
    "VK_EXT_load_store_op_none",
    "VK_EXT_multi_draw",
    "VK_EXT_nested_command_buffer",
    "VK_EXT_host_image_copy",
    "VK_EXT_map_memory_placed",
];

/// Union caller-requested device extensions with all ICD-supported DXVK and
/// vkd3d-proton extensions so a shared VkDevice satisfies both D3D11 and D3D12
/// clients (e.g. Steam CEF + Unity/UE5 D3D12 games) without missing device procs.
pub fn merge_shared_device_extensions(requested: &[&str], available: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for &ext in requested {
        if !names.iter().any(|n| n == ext) {
            names.push(String::from(ext));
        }
    }
    let has_ext_bda = names.iter().any(|n| n == "VK_EXT_buffer_device_address");
    for &ext in SHARED_DEVICE_EXTENSIONS {
        if has_ext_bda && ext == "VK_KHR_buffer_device_address" {
            continue;
        }
        if available.contains(&ext) && !names.iter().any(|n| n == ext) {
            names.push(String::from(ext));
        }
    }
    names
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
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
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
pub fn classify_vulkan_proc(name: &str) -> Option<VulkanSpecial> {
    Some(match name {
        "vkGetInstanceProcAddr" => VulkanSpecial::GetInstanceProcAddr,
        "vkGetDeviceProcAddr" => VulkanSpecial::GetDeviceProcAddr,
        "vkCreateInstance" => VulkanSpecial::CreateInstance,
        "vkDestroyInstance" => VulkanSpecial::DestroyInstance,
        "vkCreateDevice" => VulkanSpecial::CreateDevice,
        "vkDestroyDevice" => VulkanSpecial::DestroyDevice,
        "vkEnumerateInstanceExtensionProperties" => {
            VulkanSpecial::EnumerateInstanceExtensionProperties
        }
        "vkCreateWin32SurfaceKHR" => VulkanSpecial::CreateWin32SurfaceKhr,
        "vkDestroySurfaceKHR" => VulkanSpecial::DestroySurfaceKhr,
        "vkCreateSwapchainKHR" => VulkanSpecial::CreateSwapchainKhr,
        "vkDestroySwapchainKHR" => VulkanSpecial::DestroySwapchainKhr,
        "vkGetPhysicalDeviceWin32PresentationSupportKHR" => {
            VulkanSpecial::GetPhysicalDeviceWin32PresentationSupportKhr
        }
        "vkCmdSetLineWidth" => VulkanSpecial::CmdSetLineWidth,
        "vkCmdSetDepthBias" => VulkanSpecial::CmdSetDepthBias,
        "vkCmdSetBlendConstants" => VulkanSpecial::CmdSetBlendConstants,
        "vkCmdSetDepthBounds" => VulkanSpecial::CmdSetDepthBounds,
        "vkCmdSetMinSampleShading" | "vkCmdSetMinSampleShadingEXT" => {
            VulkanSpecial::CmdSetMinSampleShading
        }
        "vkCmdSetExtraPrimitiveOverestimationSizeEXT" => {
            VulkanSpecial::CmdSetExtraPrimitiveOverestimationSizeExt
        }
        "vkSetDeviceMemoryPriorityEXT" => VulkanSpecial::SetDeviceMemoryPriorityExt,
        "vkQueueSubmit" => VulkanSpecial::QueueSubmit,
        "vkQueueSubmit2" | "vkQueueSubmit2KHR" => VulkanSpecial::QueueSubmit2,
        "vkQueuePresentKHR" => VulkanSpecial::QueuePresentKhr,
        "vkQueueWaitIdle" => VulkanSpecial::QueueWaitIdle,
        "vkQueueBindSparse" => VulkanSpecial::QueueBindSparse,
        "vkDeviceWaitIdle" => VulkanSpecial::DeviceWaitIdle,
        _ => return None,
    })
}

/// Integer/pointer argument count for Win64 -> SysV Vulkan thunks.
///
/// Must never underestimate the real parameter count of a Vulkan command, or
/// SysV stack arguments (7th and beyond) and `r8`/`r9` (5th/6th) will hold
/// caller garbage instead of the Win64 arguments.
pub fn vulkan_int_arity(name: &str) -> u8 {
    match name {
        // 12+ arg commands (thunk supports up to 12 integer args)
        "vkCmdTraceRaysNV" => 12,
        // 11-arg commands
        "vkCmdWaitEvents" => 11,
        // 10-arg commands
        "vkCmdPipelineBarrier" => 10,
        // 9-arg commands
        "vkCmdBuildAccelerationStructureNV" | "vkCmdTraceRaysKHR" => 9,
        // 8-arg commands
        "vkCmdBindDescriptorSets"
        | "vkCmdBlitImage"
        | "vkGetQueryPoolResults"
        | "vkCmdCopyQueryPoolResults"
        | "vkGetPhysicalDeviceSparseImageFormatProperties" => 8,
        // 7-arg commands
        "vkCmdCopyImage"
        | "vkCmdResolveImage"
        | "vkCmdDrawIndirectCount"
        | "vkCmdDrawIndexedIndirectCount"
        | "vkCmdDrawIndirectCountKHR"
        | "vkCmdDrawIndexedIndirectCountKHR"
        | "vkCmdBindVertexBuffers2"
        | "vkCmdBindVertexBuffers2EXT"
        | "vkCmdDispatchBase"
        | "vkCmdDispatchBaseKHR"
        | "vkGetPhysicalDeviceImageFormatProperties" => 7,
        // 6-arg commands
        "vkAcquireNextImageKHR"
        | "vkCreateGraphicsPipelines"
        | "vkCreateComputePipelines"
        | "vkCmdDrawIndexed"
        | "vkCmdPushConstants"
        | "vkCmdCopyBufferToImage"
        | "vkCmdCopyImageToBuffer"
        | "vkCmdClearColorImage"
        | "vkCmdClearDepthStencilImage"
        | "vkCmdPushDescriptorSet"
        | "vkCmdPushDescriptorSetKHR"
        | "vkMapMemory" => 6,
        // 5-arg commands
        "vkCmdDraw"
        | "vkWaitForFences"
        | "vkUpdateDescriptorSets"
        | "vkCmdBindVertexBuffers"
        | "vkCmdCopyBuffer"
        | "vkCmdFillBuffer"
        | "vkCmdUpdateBuffer"
        | "vkCmdClearAttachments"
        | "vkCmdDrawIndirect"
        | "vkCmdDrawIndexedIndirect" => 5,
        "vkGetPhysicalDeviceSurfaceCapabilities2KHR" => 3,
        "vkGetPhysicalDeviceSurfaceFormats2KHR" => 4,
        // Explicit <=4-arg hot commands
        "vkDeviceWaitIdle"
        | "vkQueueWaitIdle"
        | "vkWaitForPresentKHR"
        | "vkEndCommandBuffer"
        | "vkCmdEndRenderPass"
        | "vkBeginCommandBuffer"
        | "vkDestroyDevice"
        | "vkDestroyInstance"
        | "vkGetPhysicalDeviceProperties"
        | "vkGetPhysicalDeviceFeatures"
        | "vkGetPhysicalDeviceMemoryProperties"
        | "vkQueuePresentKHR"
        | "vkAllocateCommandBuffers"
        | "vkFreeCommandBuffers"
        | "vkCmdBeginRenderPass"
        | "vkCmdBindPipeline"
        | "vkCmdBindIndexBuffer"
        | "vkCmdNextSubpass"
        | "vkCmdExecuteCommands"
        | "vkCmdSetEvent"
        | "vkCmdResetEvent"
        | "vkCmdEndQuery"
        | "vkCmdSetViewport"
        | "vkCmdSetScissor"
        | "vkCmdDispatch"
        | "vkCmdDispatchIndirect"
        | "vkCmdBeginQuery"
        | "vkCmdResetQueryPool"
        | "vkCmdWriteTimestamp"
        | "vkCmdSetStencilCompareMask"
        | "vkCmdSetStencilWriteMask"
        | "vkCmdSetStencilReference"
        | "vkCreateCommandPool"
        | "vkCreateDevice"
        | "vkCreateFence"
        | "vkCreateFramebuffer"
        | "vkCreateImageView"
        | "vkCreatePipelineLayout"
        | "vkCreateRenderPass"
        | "vkCreateSemaphore"
        | "vkCreateShaderModule"
        | "vkCreateSwapchainKHR"
        | "vkCreateBuffer"
        | "vkCreateImage"
        | "vkCreateSampler"
        | "vkCreateDescriptorPool"
        | "vkCreateDescriptorSetLayout"
        | "vkCreatePipelineCache"
        | "vkCreateQueryPool"
        | "vkCreateEvent"
        | "vkAllocateMemory"
        | "vkFreeMemory"
        | "vkUnmapMemory"
        | "vkFlushMappedMemoryRanges"
        | "vkInvalidateMappedMemoryRanges"
        | "vkBindBufferMemory"
        | "vkBindImageMemory"
        | "vkGetBufferMemoryRequirements"
        | "vkGetImageMemoryRequirements"
        | "vkGetImageSubresourceLayout"
        | "vkAllocateDescriptorSets"
        | "vkFreeDescriptorSets"
        | "vkResetDescriptorPool"
        | "vkResetCommandPool"
        | "vkResetCommandBuffer"
        | "vkResetFences"
        | "vkGetFenceStatus"
        | "vkQueueSubmit"
        | "vkQueueBindSparse"
        | "vkDestroyCommandPool"
        | "vkDestroyFence"
        | "vkDestroyFramebuffer"
        | "vkDestroyImageView"
        | "vkDestroyPipeline"
        | "vkDestroyPipelineLayout"
        | "vkDestroyRenderPass"
        | "vkDestroySemaphore"
        | "vkDestroyShaderModule"
        | "vkDestroySurfaceKHR"
        | "vkDestroySwapchainKHR"
        | "vkDestroyBuffer"
        | "vkDestroyImage"
        | "vkDestroySampler"
        | "vkDestroyDescriptorPool"
        | "vkDestroyDescriptorSetLayout"
        | "vkDestroyPipelineCache"
        | "vkDestroyQueryPool"
        | "vkDestroyEvent"
        | "vkEnumeratePhysicalDevices"
        | "vkEnumerateDeviceExtensionProperties"
        | "vkEnumerateDeviceLayerProperties"
        | "vkEnumerateInstanceLayerProperties"
        | "vkEnumerateInstanceVersion"
        | "vkGetDeviceQueue"
        | "vkGetPhysicalDeviceQueueFamilyProperties"
        | "vkGetPhysicalDeviceFormatProperties"
        | "vkGetPhysicalDeviceSurfaceCapabilitiesKHR"
        | "vkGetPhysicalDeviceSurfaceFormatsKHR"
        | "vkGetPhysicalDeviceSurfacePresentModesKHR"
        | "vkGetPhysicalDeviceSurfaceSupportKHR"
        | "vkGetSwapchainImagesKHR"
        | "vkGetPipelineCacheData"
        | "vkMergePipelineCaches" => 4,
        // Safe upper bound for any unrecognized extension command
        _ => 8,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VulkanSpecial, classify_vulkan_proc, merge_shared_device_extensions,
        merge_shared_instance_extensions, vulkan_int_arity,
    };

    #[test]
    fn shared_queue_and_device_wait_procs_classify_for_serialization() {
        assert_eq!(classify_vulkan_proc("vkQueueSubmit"), Some(VulkanSpecial::QueueSubmit));
        assert_eq!(classify_vulkan_proc("vkQueueSubmit2"), Some(VulkanSpecial::QueueSubmit2));
        assert_eq!(classify_vulkan_proc("vkQueueSubmit2KHR"), Some(VulkanSpecial::QueueSubmit2));
        assert_eq!(classify_vulkan_proc("vkQueuePresentKHR"), Some(VulkanSpecial::QueuePresentKhr));
        assert_eq!(classify_vulkan_proc("vkQueueWaitIdle"), Some(VulkanSpecial::QueueWaitIdle));
        assert_eq!(classify_vulkan_proc("vkQueueBindSparse"), Some(VulkanSpecial::QueueBindSparse));
        assert_eq!(classify_vulkan_proc("vkDeviceWaitIdle"), Some(VulkanSpecial::DeviceWaitIdle));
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
        assert!(!bda_conflict.iter().any(|s| s == "VK_KHR_buffer_device_address"));
        assert!(bda_conflict.iter().any(|s| s == "VK_EXT_descriptor_buffer"));
    }
}
