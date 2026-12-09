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
    use super::vulkan_int_arity;

    #[test]
    fn vulkan_raytracing_and_barrier_arities_do_not_truncate_args() {
        assert_eq!(vulkan_int_arity("vkCmdTraceRaysKHR"), 9);
        assert_eq!(vulkan_int_arity("vkCmdTraceRaysNV"), 12);
        assert_eq!(vulkan_int_arity("vkCmdBuildAccelerationStructureNV"), 9);
        assert_eq!(vulkan_int_arity("vkCmdPipelineBarrier"), 10);
        assert_eq!(vulkan_int_arity("vkCmdWaitEvents"), 11);
    }
}
