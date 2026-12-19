#define VK_USE_PLATFORM_WAYLAND_KHR
#include <assert.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <vulkan/vulkan.h>

#define OK(call) do { VkResult r = (call); if (r != VK_SUCCESS) { \
    fprintf(stderr, "%s returned %d\n", #call, r); return 1; } } while (0)
#define INSTANCE_FN(fn) PFN_##fn fn = (PFN_##fn)vkGetInstanceProcAddr(instance, #fn); assert(fn)
#define DEVICE_FN(fn) PFN_##fn fn = (PFN_##fn)vkGetDeviceProcAddr(device, #fn); assert(fn)
#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

int main(void)
{
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_3};
    const char *ie[] = {"VK_KHR_surface", "VK_KHR_wayland_surface", "VK_KHR_get_physical_device_properties2"};
    VkInstanceCreateInfo ci = {
        .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app,
        .enabledExtensionCount = COUNT(ie), .ppEnabledExtensionNames = ie,
    };
    VkInstance instance;
    OK(vkCreateInstance(&ci, NULL, &instance));
    uint32_t count = 0;
    OK(vkEnumeratePhysicalDevices(instance, &count, NULL));
    assert(count == 1);
    VkPhysicalDevice gpu;
    OK(vkEnumeratePhysicalDevices(instance, &count, &gpu));
    VkPhysicalDeviceDrmPropertiesEXT drm = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT};
    VkPhysicalDeviceProperties2 props = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, .pNext = &drm};
    vkGetPhysicalDeviceProperties2(gpu, &props);
    assert(drm.hasRender && drm.renderMajor == 226 && drm.renderMinor == 128);
    assert(!strcmp(props.properties.deviceName, "ICD test GPU"));
    VkPhysicalDeviceGroupProperties group = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_GROUP_PROPERTIES};
    OK(vkEnumeratePhysicalDeviceGroups(instance, &count, &group));
    assert(count == 1 && group.physicalDeviceCount == 1 && group.physicalDevices[0] == gpu);

    VkExtensionProperties ext[64];
    count = COUNT(ext);
    OK(vkEnumerateDeviceExtensionProperties(gpu, NULL, &count, ext));
    const char *de[] = {"VK_KHR_external_memory_fd", "VK_EXT_external_memory_dma_buf",
                        "VK_KHR_video_queue", "VK_KHR_video_decode_queue", "VK_KHR_video_decode_h264",
                        "VK_EXT_physical_device_drm", "VK_KHR_external_semaphore_fd", "VK_KHR_swapchain"};
    for (size_t i = 0; i < COUNT(de); ++i) {
        uint32_t j = 0;
        while (j < count && strcmp(de[i], ext[j].extensionName))
            ++j;
        assert(j < count);
    }
    INSTANCE_FN(vkGetPhysicalDeviceVideoCapabilitiesKHR);
    VkVideoDecodeH264ProfileInfoKHR codec = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PROFILE_INFO_KHR,
        .stdProfileIdc = STD_VIDEO_H264_PROFILE_IDC_MAIN,
        .pictureLayout = VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR,
    };
    VkVideoProfileInfoKHR profile = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_PROFILE_INFO_KHR, .pNext = &codec,
        .videoCodecOperation = VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
        .chromaSubsampling = VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
        .lumaBitDepth = VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
        .chromaBitDepth = VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
    };
    VkVideoCapabilitiesKHR caps = {.sType = VK_STRUCTURE_TYPE_VIDEO_CAPABILITIES_KHR};
    OK(vkGetPhysicalDeviceVideoCapabilitiesKHR(gpu, &profile, &caps));
    assert(caps.maxCodedExtent.width == 3840);

    INSTANCE_FN(vkCreateWaylandSurfaceKHR);
    VkWaylandSurfaceCreateInfoKHR surface_info = {
        .sType = VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR,
        .display = (void *)&app, .surface = (void *)&ci,
    };
    VkSurfaceKHR surface;
    OK(vkCreateWaylandSurfaceKHR(instance, &surface_info, NULL, &surface));
    VkBool32 present = VK_FALSE;
    OK(vkGetPhysicalDeviceSurfaceSupportKHR(gpu, 0, surface, &present));
    assert(present);

    float priority = 1.f;
    VkDeviceQueueCreateInfo qci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &priority,
    };
    VkDeviceGroupDeviceCreateInfo dg = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_GROUP_DEVICE_CREATE_INFO,
        .physicalDeviceCount = 1, .pPhysicalDevices = &gpu,
    };
    VkPhysicalDeviceVulkan13Features features = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES, .pNext = &dg,
        .synchronization2 = VK_TRUE,
    };
    VkDeviceCreateInfo dci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &features,
        .queueCreateInfoCount = 1, .pQueueCreateInfos = &qci,
        .enabledExtensionCount = COUNT(de), .ppEnabledExtensionNames = de,
    };
    VkDevice device;
    OK(vkCreateDevice(gpu, &dci, NULL, &device));
    assert(group.physicalDevices[0] == gpu && features.pNext == &dg);
    assert(!vkGetDeviceProcAddr(device, "vkCmdEncodeVideoKHR"));
    assert(!vkGetDeviceProcAddr(device, "vkNoSuchCommand"));
    VkQueue queue, again;
    vkGetDeviceQueue(device, 0, 0, &queue);
    VkDeviceQueueInfo2 qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_INFO_2};
    vkGetDeviceQueue2(device, &qi, &again);
    assert(queue && queue == again);
    VkCommandPoolCreateInfo pci = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    VkCommandPool pool;
    OK(vkCreateCommandPool(device, &pci, NULL, &pool));
    VkCommandBufferAllocateInfo ai = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 2,
    };
    VkCommandBuffer buffers[2];
    OK(vkAllocateCommandBuffers(device, &ai, buffers));
    assert(buffers[0] && buffers[1] && buffers[0] != buffers[1]);

    VkExportMemoryAllocateInfo external = {
        .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO,
        .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    VkMemoryAllocateInfo mi = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &external, .allocationSize = 4096,
    };
    VkDeviceMemory memory;
    OK(vkAllocateMemory(device, &mi, NULL, &memory));
    void *mapping;
    OK(vkMapMemory(device, memory, 0, sizeof(uint32_t), 0, &mapping));
    *(uint32_t *)mapping = 12345;
    vkUnmapMemory(device, memory);
    DEVICE_FN(vkGetMemoryFdKHR);
    VkMemoryGetFdInfoKHR fi = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR, .memory = memory,
        .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
    };
    int fd = -1;
    OK(vkGetMemoryFdKHR(device, &fi, &fd));
    assert(fd >= 0 && fcntl(fd, F_GETFD) == FD_CLOEXEC);
    close(fd);

    DEVICE_FN(vkCreateVideoSessionKHR);
    DEVICE_FN(vkCmdBeginVideoCodingKHR);
    DEVICE_FN(vkCmdDecodeVideoKHR);
    DEVICE_FN(vkCmdEndVideoCodingKHR);
    DEVICE_FN(vkDestroyVideoSessionKHR);
    VkVideoSessionCreateInfoKHR vsi = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_SESSION_CREATE_INFO_KHR,
        .pVideoProfile = &profile, .maxCodedExtent = {1920, 1080},
        .pStdHeaderVersion = &caps.stdHeaderVersion,
    };
    VkVideoSessionKHR session;
    OK(vkCreateVideoSessionKHR(device, &vsi, NULL, &session));
    VkCommandBufferBeginInfo begin = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    OK(vkBeginCommandBuffer(buffers[0], &begin));
    vkCmdSetLineWidth(buffers[0], 1.5f);
    VkVideoBeginCodingInfoKHR start = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_BEGIN_CODING_INFO_KHR, .videoSession = session,
    };
    VkVideoDecodeInfoKHR decode = {.sType = VK_STRUCTURE_TYPE_VIDEO_DECODE_INFO_KHR};
    VkVideoEndCodingInfoKHR end = {.sType = VK_STRUCTURE_TYPE_VIDEO_END_CODING_INFO_KHR};
    vkCmdBeginVideoCodingKHR(buffers[0], &start);
    vkCmdDecodeVideoKHR(buffers[0], &decode);
    vkCmdEndVideoCodingKHR(buffers[0], &end);
    OK(vkEndCommandBuffer(buffers[0]));
    VkSubmitInfo submit = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = buffers,
    };
    OK(vkQueueSubmit(queue, 1, &submit, VK_NULL_HANDLE));
    OK(vkQueueWaitIdle(queue));
    VkCommandBufferSubmitInfo command = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, .commandBuffer = buffers[0],
    };
    VkSubmitInfo2 submit2 = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2, .commandBufferInfoCount = 1, .pCommandBufferInfos = &command,
    };
    OK(vkQueueSubmit2(queue, 1, &submit2, VK_NULL_HANDLE));
    assert(command.commandBuffer == buffers[0]);
    OK(vkQueueWaitIdle(queue));
    vkDestroyVideoSessionKHR(device, session, NULL);
    DEVICE_FN(vkGetSemaphoreFdKHR);
    DEVICE_FN(vkImportSemaphoreFdKHR);
    VkExportSemaphoreCreateInfo external_sem = {
        .sType = VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO,
        .handleTypes = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT,
    };
    VkSemaphoreCreateInfo sci = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, .pNext = &external_sem};
    VkSemaphore sem;
    OK(vkCreateSemaphore(device, &sci, NULL, &sem));
    VkSemaphoreGetFdInfoKHR get = {
        .sType = VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR, .semaphore = sem,
        .handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_OPAQUE_FD_BIT,
    };
    OK(vkGetSemaphoreFdKHR(device, &get, &fd));
    VkImportSemaphoreFdInfoKHR put = {
        .sType = VK_STRUCTURE_TYPE_IMPORT_SEMAPHORE_FD_INFO_KHR, .semaphore = sem,
        .handleType = get.handleType, .fd = fd,
    };
    OK(vkImportSemaphoreFdKHR(device, &put));
    assert(fcntl(fd, F_GETFD) < 0);

    VkSwapchainCreateInfoKHR swap_info = {
        .sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = surface, .minImageCount = 2,
        .imageFormat = VK_FORMAT_B8G8R8A8_UNORM, .imageExtent = {640, 480}, .imageArrayLayers = 1,
        .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, .preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
        .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = VK_PRESENT_MODE_FIFO_KHR,
    };
    VkSwapchainKHR swap;
    OK(vkCreateSwapchainKHR(device, &swap_info, NULL, &swap));
    uint32_t index;
    OK(vkAcquireNextImageKHR(device, swap, UINT64_MAX, sem, VK_NULL_HANDLE, &index));
    VkPresentInfoKHR frame = {
        .sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, .waitSemaphoreCount = 1, .pWaitSemaphores = &sem,
        .swapchainCount = 1, .pSwapchains = &swap, .pImageIndices = &index,
    };
    OK(vkQueuePresentKHR(queue, &frame));
    OK(vkQueueWaitIdle(queue));
    vkDestroySwapchainKHR(device, swap, NULL);
    vkDestroySemaphore(device, sem, NULL);

    vkFreeMemory(device, memory, NULL);
    vkFreeCommandBuffers(device, pool, 1, buffers);
    vkDestroyCommandPool(device, pool, NULL);
    vkDestroyDevice(device, NULL);
    vkDestroySurfaceKHR(instance, surface, NULL);
    vkDestroyInstance(instance, NULL);
    puts("PASS  Vulkan 1.3, DRM 226:128, Wayland present, DMA-BUF, semaphore FD, H.264, queue submissions, teardown");
    return 0;
}
