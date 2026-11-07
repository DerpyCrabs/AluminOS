/* SPDX-License-Identifier: MIT */
#include "SDL_internal.h"
#include "../SDL_vulkan_internal.h"
#include "../SDL_sysvideo.h"
#include "SDL_aluminosvideo.h"

/* Native WSI constructor: the window token binds the surface to its owner.
 * No dynamic loader, fd, X11/Wayland connection or headless surface emulation.
 * Standard KHR_surface/KHR_swapchain operations use the returned dispatch. */
extern PFN_vkVoidFunction aluminos_window_v1_vulkan_proc(VkInstance, const char *);
extern VkResult aluminos_window_v1_vulkan_surface(uint64_t, VkInstance, const VkAllocationCallbacks *, VkSurfaceKHR *);
extern VkBool32 aluminos_window_v1_vulkan_support(VkInstance, VkPhysicalDevice, uint32_t);

static bool NativeLoad(SDL_VideoDevice *device, const char *path)
{
    if (path && *path) return SDL_SetError("AluminOS Vulkan uses the admitted native driver");
    device->vulkan_config.vkGetInstanceProcAddr = (SDL_FunctionPointer)aluminos_window_v1_vulkan_proc;
    device->vulkan_config.vkEnumerateInstanceExtensionProperties =
        (SDL_FunctionPointer)aluminos_window_v1_vulkan_proc(VK_NULL_HANDLE, "vkEnumerateInstanceExtensionProperties");
    if (!device->vulkan_config.vkEnumerateInstanceExtensionProperties) return SDL_SetError("Native Vulkan dispatch unavailable");
    /* SDL's loaded marker only. This backend never passes it to SDL_UnloadObject. */
    device->vulkan_config.loader_handle = (SDL_SharedObject *)device;
    return true;
}
static void NativeUnload(SDL_VideoDevice *device)
{
    device->vulkan_config.loader_handle = NULL;
    device->vulkan_config.vkGetInstanceProcAddr = NULL;
    device->vulkan_config.vkEnumerateInstanceExtensionProperties = NULL;
}
static const char *const *NativeExtensions(SDL_VideoDevice *device, Uint32 *count)
{
    (void)device;
    static const char *const extensions[] = {VK_KHR_SURFACE_EXTENSION_NAME};
    *count = SDL_arraysize(extensions);
    return extensions;
}
static bool NativeSurface(SDL_VideoDevice *device, SDL_Window *window, VkInstance instance,
                          const VkAllocationCallbacks *allocator, VkSurfaceKHR *surface)
{
    (void)device;
    VkResult result = aluminos_window_v1_vulkan_surface(window->internal->token, instance, allocator, surface);
    return result == VK_SUCCESS ? true : SDL_SetError("Native Vulkan surface creation failed (%d)", result);
}
static void NativeDestroySurface(SDL_VideoDevice *device, VkInstance instance, VkSurfaceKHR surface,
                                 const VkAllocationCallbacks *allocator)
{
    (void)device;
    PFN_vkDestroySurfaceKHR destroy = (PFN_vkDestroySurfaceKHR)aluminos_window_v1_vulkan_proc(instance, "vkDestroySurfaceKHR");
    if (destroy) destroy(instance, surface, allocator);
    else SDL_SetError("Native Vulkan surface destruction unavailable");
}
static bool NativeSupport(SDL_VideoDevice *device, VkInstance instance, VkPhysicalDevice physical, Uint32 family)
{
    (void)device;
    return aluminos_window_v1_vulkan_support(instance, physical, family) != VK_FALSE;
}
void AluminosSDL_InstallVulkan(SDL_VideoDevice *device)
{
    device->Vulkan_LoadLibrary = NativeLoad;
    device->Vulkan_UnloadLibrary = NativeUnload;
    device->Vulkan_GetInstanceExtensions = NativeExtensions;
    device->Vulkan_CreateSurface = NativeSurface;
    device->Vulkan_DestroySurface = NativeDestroySurface;
    device->Vulkan_GetPresentationSupport = NativeSupport;
}
