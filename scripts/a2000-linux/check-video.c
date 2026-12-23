/* SPDX-License-Identifier: MIT */
/* Run the shared AluminOS H.264 test through the Linux Vulkan loader. */
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <vulkan/vulkan.h>

/* The qualification header uses an explicit device dispatch table. Populate
 * just its public Vulkan calls, without linking against Mesa internals. */
#define VIDEO_CALLS(X) \
    X(AllocateCommandBuffers) X(AllocateMemory) X(BeginCommandBuffer) \
    X(BindBufferMemory) X(BindImageMemory) X(BindVideoSessionMemoryKHR) \
    X(CmdBeginVideoCodingKHR) X(CmdControlVideoCodingKHR) X(CmdCopyImageToBuffer) \
    X(CmdDecodeVideoKHR) X(CmdEndVideoCodingKHR) X(CmdPipelineBarrier) \
    X(CmdPipelineBarrier2) X(CreateBuffer) X(CreateCommandPool) X(CreateFence) \
    X(CreateImage) X(CreateImageView) X(CreateVideoSessionKHR) \
    X(CreateVideoSessionParametersKHR) X(DestroyBuffer) X(DestroyCommandPool) \
    X(DestroyFence) X(DestroyImage) X(DestroyImageView) X(DestroyVideoSessionKHR) \
    X(DestroyVideoSessionParametersKHR) X(DeviceWaitIdle) X(EndCommandBuffer) \
    X(FreeMemory) X(GetBufferMemoryRequirements) X(GetImageMemoryRequirements) \
    X(GetVideoSessionMemoryRequirementsKHR) X(MapMemory) X(QueueSubmit) \
    X(ResetCommandPool) X(ResetFences) X(UnmapMemory) X(WaitForFences)

struct vk_device_dispatch_table {
#define FIELD(name) PFN_vk##name name;
    VIDEO_CALLS(FIELD)
#undef FIELD
};

#include "native_video_qualification.h"

static bool decode(VkPhysicalDevice gpu, VkDevice dev, uint32_t graphics, uint32_t video,
                   PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR caps)
{
    struct vk_device_dispatch_table dispatch;
#define LOAD(name) \
    dispatch.name = (PFN_vk##name)vkGetDeviceProcAddr(dev, "vk" #name); \
    if (!dispatch.name) { fprintf(stderr, "missing vk" #name "\n"); return false; }
    VIDEO_CALLS(LOAD)
#undef LOAD
    VkPhysicalDeviceMemoryProperties heaps;
    vkGetPhysicalDeviceMemoryProperties(gpu, &heaps);
    VkQueue gr, vd;
    vkGetDeviceQueue(dev, graphics, 0, &gr);
    vkGetDeviceQueue(dev, video, 0, &vd);
    return qualify_h264_frame(&dispatch, gpu, dev, gr, vd, graphics, video, &heaps, caps,
                              vkGetPhysicalDeviceFormatProperties2, NULL, NULL);
}

static bool probe(VkInstance instance, VkPhysicalDevice gpu, dev_t node)
{
    VkPhysicalDevicePCIBusInfoPropertiesEXT pci = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PCI_BUS_INFO_PROPERTIES_EXT};
    VkPhysicalDeviceDrmPropertiesEXT drm = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT, .pNext = &pci};
    VkPhysicalDeviceDriverProperties driver = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES, .pNext = &drm};
    VkPhysicalDeviceProperties2 info = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, .pNext = &driver};
    vkGetPhysicalDeviceProperties2(gpu, &info);
    const VkPhysicalDeviceProperties *p = &info.properties;
    if (p->vendorID != 0x10de || p->deviceID != 0x2531 ||
        p->deviceType != VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ||
        driver.driverID != VK_DRIVER_ID_MESA_NVK || strcmp(driver.driverName, "NVK") ||
        !drm.hasRender || drm.renderMajor != major(node) || drm.renderMinor != minor(node)) {
        fprintf(stderr, "wrong GPU, ICD or render node: %s (%s)\n", p->deviceName, driver.driverName);
        return false;
    }

    uint32_t count, graphics = UINT32_MAX, video = UINT32_MAX;
    vkGetPhysicalDeviceQueueFamilyProperties2(gpu, &count, NULL);
    if (!count || count > 16)
        return false;
    VkQueueFamilyVideoPropertiesKHR codecs[16];
    VkQueueFamilyProperties2 families[16];
    for (uint32_t i = 0; i < count; ++i) {
        codecs[i] = (VkQueueFamilyVideoPropertiesKHR){
            .sType = VK_STRUCTURE_TYPE_QUEUE_FAMILY_VIDEO_PROPERTIES_KHR};
        families[i] = (VkQueueFamilyProperties2){
            .sType = VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2, .pNext = &codecs[i]};
    }
    vkGetPhysicalDeviceQueueFamilyProperties2(gpu, &count, families);
    for (uint32_t i = 0; i < count; ++i) {
        const VkQueueFamilyProperties *q = &families[i].queueFamilyProperties;
        if (!q->queueCount)
            continue;
        if (q->queueFlags & VK_QUEUE_GRAPHICS_BIT)
            graphics = i;
        if ((q->queueFlags & VK_QUEUE_VIDEO_DECODE_BIT_KHR) &&
            (codecs[i].videoCodecOperations & VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR))
            video = i;
    }
    if (graphics == UINT32_MAX || video == UINT32_MAX || graphics == video) {
        fprintf(stderr, "expected separate graphics and H.264 decode queues\n");
        return false;
    }
    PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR caps =
        (PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR)vkGetInstanceProcAddr(
            instance, "vkGetPhysicalDeviceVideoCapabilitiesKHR");
    if (!caps) {
        fprintf(stderr, "missing vkGetPhysicalDeviceVideoCapabilitiesKHR\n");
        return false;
    }
    const char *extensions[] = {VK_KHR_VIDEO_QUEUE_EXTENSION_NAME,
                                VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME,
                                VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME};
    float priority = 1;
    VkDeviceQueueCreateInfo queues[2] = {
        {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = graphics,
         .queueCount = 1, .pQueuePriorities = &priority},
        {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = video,
         .queueCount = 1, .pQueuePriorities = &priority}};
    VkPhysicalDeviceSynchronization2Features sync = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES,
        .synchronization2 = VK_TRUE};
    VkDeviceCreateInfo create = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &sync,
        .queueCreateInfoCount = 2, .pQueueCreateInfos = queues,
        .enabledExtensionCount = 3, .ppEnabledExtensionNames = extensions};
    VkDevice dev;
    VkResult result = vkCreateDevice(gpu, &create, NULL, &dev);
    if (result != VK_SUCCESS) {
        fprintf(stderr, "H.264 vkCreateDevice failed: %d\n", result);
        return false;
    }
    printf("A2000: NVK VIDEO DEVICE pci=%04x:%02x:%02x.%x render=%u:%u driver=%s graphics=%u video=%u\n",
           pci.pciDomain, pci.pciBus, pci.pciDevice, pci.pciFunction, major(node), minor(node),
           driver.driverName, graphics, video);
    fflush(stdout);
    bool ok = decode(gpu, dev, graphics, video, caps);
    vkDestroyDevice(dev, NULL);
    return ok;
}

int main(int argc, char **argv)
{
    struct stat status;
    if (argc != 2 || stat(argv[1], &status) || !S_ISCHR(status.st_mode))
        return 2;
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
                             .pApplicationName = "Nova H.264", .apiVersion = VK_API_VERSION_1_3};
    VkInstanceCreateInfo create = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                                   .pApplicationInfo = &app};
    VkInstance instance;
    VkResult result = vkCreateInstance(&create, NULL, &instance);
    if (result != VK_SUCCESS) {
        fprintf(stderr, "vkCreateInstance failed: %d\n", result);
        return 1;
    }
    uint32_t count = 1;
    VkPhysicalDevice gpu;
    result = vkEnumeratePhysicalDevices(instance, &count, &gpu);
    bool ok = result == VK_SUCCESS && count == 1 && probe(instance, gpu, status.st_rdev);
    vkDestroyInstance(instance, NULL);
    if (!ok) {
        fprintf(stderr, "A2000: NVK VIDEO FAIL\n");
        return 1;
    }
    puts("A2000: NVK VIDEO PASS codec=h264 profile=baseline size=128x128 format=NV12 bytes=24576 y=81 u=90 v=240");
    return 0;
}
