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
    GetPhysicalDeviceWin32PresentationSupportKhr,
    CmdSetLineWidth,
    CmdSetDepthBias,
    CmdSetBlendConstants,
    CmdSetDepthBounds,
    CmdSetMinSampleShading,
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
        _ => return None,
    })
}
