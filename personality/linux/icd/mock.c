#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <vulkan/vulkan.h>

#include "aluminos_vk_abi.h"

#define INSTANCE 0x100000001ULL
#define PHYSICAL 0x200000002ULL
#define DEVICE   0x300000003ULL
#define QUEUE    0x400000004ULL
#define BUFFER   0x500000005ULL
#define POOL     0x600000006ULL
#define MEMORY   0x700000007ULL
#define SESSION  0x800000008ULL
#define SURFACE  0x900000009ULL
#define SWAP     0xa0000000aULL
#define SEM      0xb0000000bULL

static int device_fd = -1;
static int live_fd = -1;
static int live_device;
static int video_checked, fd_checked, submitted, decoded, denied;
static uint32_t mapping;

int open(const char *path, int flags, ...)
{
    if (!strcmp(path, ALUMINOS_VK_DEVICE)) {
        assert((flags & O_CLOEXEC) && (flags & O_RDWR));
        assert(device_fd < 0);
        return device_fd = memfd_create("vk-test", MFD_CLOEXEC);
    }
    int mode = 0;
    if ((flags & O_CREAT) || (flags & O_TMPFILE) == O_TMPFILE) {
        va_list ap;
        va_start(ap, flags);
        mode = va_arg(ap, int);
        va_end(ap);
    }
    return syscall(SYS_openat, AT_FDCWD, path, flags, mode);
}

int close(int fd)
{
    if (fd >= 0 && fd == device_fd) {
        assert(live_fd < 0);
        device_fd = -1;
    }
    return syscall(SYS_close, fd);
}

static const VkExtensionProperties instance_ext[] = {
    {"VK_KHR_surface", 25}, {"VK_KHR_wayland_surface", 6},
    {"VK_KHR_get_physical_device_properties2", 2},
};

static const VkExtensionProperties device_ext[] = {
    {"VK_KHR_external_memory_fd", 1}, {"VK_EXT_external_memory_dma_buf", 1},
    {"VK_EXT_physical_device_drm", 1}, {"VK_KHR_video_queue", 8},
    {"VK_KHR_video_decode_queue", 8}, {"VK_KHR_video_decode_h264", 9},
    {"VK_KHR_external_semaphore_fd", 1}, {"VK_EXT_image_drm_format_modifier", 2},
    {"VK_KHR_swapchain", 70},
};

static VkResult extensions(uint32_t *count, VkExtensionProperties *out,
                            const VkExtensionProperties *list, uint32_t n)
{
    if (!out) {
        *count = n;
        return VK_SUCCESS;
    }
    if (*count > n)
        *count = n;
    memcpy(out, list, *count * sizeof(*out));
    return *count < n ? VK_INCOMPLETE : VK_SUCCESS;
}

static void properties(VkPhysicalDeviceProperties *p)
{
    *p = (VkPhysicalDeviceProperties){
        .apiVersion = VK_API_VERSION_1_3, .deviceType = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU,
        .vendorID = 0x8086, .deviceID = 123, .deviceName = "ICD test GPU",
    };
}

#define IS(fn) (!strcmp(name, "vk" #fn))
#define CHECK(id, n) assert(c->handle == (id) && c->arg_count == (n))
#define AT(type, i) ((type *)(uintptr_t)c->args[i])
#define SET(i, val) (*AT(uint64_t, i) = (val))

static VkResult dispatch(struct aluminos_vk_call *c)
{
    const char *name = (void *)c->name_ptr;
    assert(!c->op_id && c->arg_count <= 12);
    if (c->handle)
        assert(live_fd == device_fd);
    if (IS(EnumerateInstanceVersion)) {
        CHECK(0, 1);
        *AT(uint32_t, 0) = VK_API_VERSION_1_3;
    } else if (IS(EnumerateInstanceExtensionProperties)) {
        CHECK(0, 3);
        return extensions(AT(uint32_t, 1), AT(VkExtensionProperties, 2), instance_ext,
                          sizeof(instance_ext) / sizeof(*instance_ext));
    } else if (IS(CreateInstance)) {
        CHECK(0, 3);
        assert(live_fd < 0 && AT(VkInstanceCreateInfo, 0)->sType == VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO);
        live_fd = device_fd;
        SET(2, INSTANCE);
    } else if (IS(EnumeratePhysicalDevices)) {
        CHECK(INSTANCE, 2);
        *AT(uint32_t, 0) = 1;
        if (c->args[1])
            SET(1, PHYSICAL);
    } else if (IS(EnumeratePhysicalDeviceGroups)) {
        CHECK(INSTANCE, 2);
        *AT(uint32_t, 0) = 1;
        if (c->args[1]) {
            VkPhysicalDeviceGroupProperties *g = AT(VkPhysicalDeviceGroupProperties, 1);
            g->physicalDeviceCount = 1;
            g->physicalDevices[0] = (VkPhysicalDevice)PHYSICAL;
        }
    } else if (IS(GetPhysicalDeviceProperties)) {
        CHECK(PHYSICAL, 1);
        properties(AT(VkPhysicalDeviceProperties, 0));
    } else if (IS(GetPhysicalDeviceProperties2) || IS(GetPhysicalDeviceProperties2KHR)) {
        CHECK(PHYSICAL, 1);
        VkPhysicalDeviceProperties2 *p = AT(VkPhysicalDeviceProperties2, 0);
        properties(&p->properties);
        for (VkBaseOutStructure *b = p->pNext; b; b = b->pNext) {
            if (b->sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT) {
                VkPhysicalDeviceDrmPropertiesEXT *drm = (void *)b;
                drm->hasRender = VK_TRUE;
                drm->renderMajor = 226;
                drm->renderMinor = 128;
            }
        }
    } else if (IS(EnumerateDeviceExtensionProperties)) {
        CHECK(PHYSICAL, 3);
        return extensions(AT(uint32_t, 1), AT(VkExtensionProperties, 2), device_ext,
                          sizeof(device_ext) / sizeof(*device_ext));
    } else if (IS(GetPhysicalDeviceVideoCapabilitiesKHR)) {
        CHECK(PHYSICAL, 2);
        assert(AT(VkVideoProfileInfoKHR, 0)->videoCodecOperation == VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR);
        AT(VkVideoCapabilitiesKHR, 1)->maxCodedExtent = (VkExtent2D){3840, 2160};
        ++video_checked;
    } else if (IS(CreateWaylandSurfaceKHR)) {
        CHECK(INSTANCE, 3);
        SET(2, SURFACE);
    } else if (IS(GetPhysicalDeviceSurfaceSupportKHR)) {
        CHECK(PHYSICAL, 3);
        assert(c->args[1] == SURFACE);
        *AT(VkBool32, 2) = VK_TRUE;
    } else if (IS(DestroySurfaceKHR)) {
        CHECK(INSTANCE, 2);
        assert(c->args[0] == SURFACE);
    } else if (IS(CreateDevice)) {
        CHECK(PHYSICAL, 3);
        const VkBaseInStructure *p = AT(VkDeviceCreateInfo, 0)->pNext;
        while (p && p->sType != VK_STRUCTURE_TYPE_DEVICE_GROUP_DEVICE_CREATE_INFO)
            p = p->pNext;
        assert(p && (uint64_t)((const VkDeviceGroupDeviceCreateInfo *)p)->pPhysicalDevices[0] == PHYSICAL);
        SET(2, DEVICE);
        live_device = 1;
    } else if (IS(GetDeviceQueue) || IS(GetDeviceQueue2)) {
        CHECK(DEVICE, IS(GetDeviceQueue) ? 3u : 2u);
        SET(c->arg_count - 1, QUEUE);
    } else if (IS(CreateSemaphore)) {
        CHECK(DEVICE, 3);
        SET(2, SEM);
    } else if (IS(GetSemaphoreFdKHR)) {
        CHECK(DEVICE, 2);
        assert((uint64_t)AT(VkSemaphoreGetFdInfoKHR, 0)->semaphore == SEM);
        *AT(int, 1) = memfd_create("sync-test", MFD_CLOEXEC);
    } else if (IS(ImportSemaphoreFdKHR)) {
        CHECK(DEVICE, 1);
        VkImportSemaphoreFdInfoKHR *info = AT(VkImportSemaphoreFdInfoKHR, 0);
        assert((uint64_t)info->semaphore == SEM && info->fd >= 0);
        assert(close(info->fd) == 0);
    } else if (IS(DestroySemaphore)) {
        CHECK(DEVICE, 2);
        assert(c->args[0] == SEM);
    } else if (IS(CreateSwapchainKHR)) {
        CHECK(DEVICE, 3);
        assert((uint64_t)AT(VkSwapchainCreateInfoKHR, 0)->surface == SURFACE);
        SET(2, SWAP);
    } else if (IS(AcquireNextImageKHR)) {
        CHECK(DEVICE, 5);
        assert(c->args[0] == SWAP && c->args[1] == UINT64_MAX && c->args[2] == SEM);
        *AT(uint32_t, 4) = 1;
    } else if (IS(QueuePresentKHR)) {
        CHECK(QUEUE, 1);
        VkPresentInfoKHR *p = AT(VkPresentInfoKHR, 0);
        assert(p->swapchainCount == 1 && (uint64_t)p->pSwapchains[0] == SWAP);
        assert(*p->pImageIndices == 1 && (uint64_t)p->pWaitSemaphores[0] == SEM);
    } else if (IS(DestroySwapchainKHR)) {
        CHECK(DEVICE, 2);
        assert(c->args[0] == SWAP);
    } else if (IS(CreateCommandPool)) {
        CHECK(DEVICE, 3);
        SET(2, POOL);
    } else if (IS(AllocateCommandBuffers)) {
        CHECK(DEVICE, 2);
        VkCommandBufferAllocateInfo *info = AT(VkCommandBufferAllocateInfo, 0);
        assert((uint64_t)info->commandPool == POOL && info->commandBufferCount == 2);
        AT(uint64_t, 1)[0] = BUFFER;
        AT(uint64_t, 1)[1] = BUFFER + 1;
    } else if (IS(AllocateMemory)) {
        CHECK(DEVICE, 3);
        SET(2, MEMORY);
    } else if (IS(MapMemory)) {
        CHECK(DEVICE, 5);
        assert(c->args[0] == MEMORY && c->args[2] == sizeof(mapping));
        *AT(void *, 4) = &mapping;
    } else if (IS(UnmapMemory) || IS(FreeMemory)) {
        CHECK(DEVICE, IS(UnmapMemory) ? 1u : 2u);
        assert(c->args[0] == MEMORY && mapping == 12345);
    } else if (IS(GetMemoryFdKHR)) {
        CHECK(DEVICE, 2);
        assert((uint64_t)AT(VkMemoryGetFdInfoKHR, 0)->memory == MEMORY);
        assert(AT(VkMemoryGetFdInfoKHR, 0)->handleType == VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT);
        *AT(int, 1) = memfd_create("dma-test", MFD_CLOEXEC);
        ++fd_checked;
    } else if (IS(CreateVideoSessionKHR)) {
        CHECK(DEVICE, 3);
        assert(AT(VkVideoSessionCreateInfoKHR, 0)->pVideoProfile->videoCodecOperation ==
               VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR);
        SET(2, SESSION);
    } else if (IS(BeginCommandBuffer) || IS(EndCommandBuffer)) {
        CHECK(BUFFER, IS(BeginCommandBuffer) ? 1u : 0u);
    } else if (IS(CmdSetLineWidth)) {
        CHECK(BUFFER, 1);
        assert(c->args[0] == 0x3fc00000);
    } else if (IS(CmdBeginVideoCodingKHR)) {
        CHECK(BUFFER, 1);
        assert((uint64_t)AT(VkVideoBeginCodingInfoKHR, 0)->videoSession == SESSION);
    } else if (IS(CmdDecodeVideoKHR) || IS(CmdEndVideoCodingKHR)) {
        CHECK(BUFFER, 1);
        decoded += IS(CmdDecodeVideoKHR);
    } else if (IS(QueueSubmit) || IS(QueueSubmit2)) {
        CHECK(QUEUE, 3);
        assert(c->args[0] == 1);
        VkCommandBuffer cmd = IS(QueueSubmit) ? AT(VkSubmitInfo, 1)->pCommandBuffers[0] :
            AT(VkSubmitInfo2, 1)->pCommandBufferInfos[0].commandBuffer;
        assert((uint64_t)cmd == BUFFER);
        ++submitted;
    } else if (IS(QueueWaitIdle)) {
        CHECK(QUEUE, 0);
    } else if (IS(DestroyVideoSessionKHR)) {
        CHECK(DEVICE, 2);
        assert(c->args[0] == SESSION);
    } else if (IS(FreeCommandBuffers)) {
        CHECK(DEVICE, 3);
        assert(c->args[0] == POOL && c->args[1] == 1 && *AT(uint64_t, 2) == BUFFER);
    } else if (IS(DestroyCommandPool)) {
        CHECK(DEVICE, 2);
        assert(c->args[0] == POOL);
    } else if (IS(DestroyDevice)) {
        CHECK(DEVICE, 1);
        assert(live_device && fd_checked && submitted == 2 && decoded && denied);
        live_device = 0;
    } else if (IS(DestroyInstance)) {
        CHECK(INSTANCE, 1);
        assert(video_checked && !live_device);
        live_fd = -1;
    } else {
        fprintf(stderr, "Unexpected call %s\n", name);
        abort();
    }
    return VK_SUCCESS;
}

int ioctl(int fd, unsigned long op, ...)
{
    va_list ap;
    va_start(ap, op);
    void *data = va_arg(ap, void *);
    va_end(ap);
    if (fd != device_fd || fd < 0)
        return syscall(SYS_ioctl, fd, op, data);
    if (op == ALUMINOS_VK_IOC_INFO) {
        *(struct aluminos_vk_info *)data = (struct aluminos_vk_info){
            .abi_version = 1, .api_version = VK_API_VERSION_1_3, .render_major = 226, .render_minor = 128,
            .flags = ALUMINOS_VK_GPU_READY | ALUMINOS_VK_H264,
        };
    } else if (op == ALUMINOS_VK_IOC_HAS_PROC) {
        struct aluminos_vk_has_proc *query = data;
        const char *name = (void *)query->name_ptr;
        assert(!query->reserved && !query->supported);
        assert(query->handle == INSTANCE || (query->handle == DEVICE && live_device));
        if (IS(GetPhysicalDeviceVideoCapabilitiesKHR))
            assert(query->scope == ALUMINOS_VK_PHYSICAL_DEVICE && query->handle == INSTANCE);
        if (IS(GetMemoryFdKHR) || IS(CreateVideoSessionKHR))
            assert(query->scope == ALUMINOS_VK_DEVICE_SCOPE);
        if (IS(CmdEncodeVideoKHR)) {
            ++denied;
            return 0;
        }
        query->supported = IS(GetPhysicalDeviceProperties2KHR) || IS(GetPhysicalDeviceVideoCapabilitiesKHR) ||
            IS(CreateWaylandSurfaceKHR) || IS(GetPhysicalDeviceSurfaceSupportKHR) || IS(DestroySurfaceKHR) ||
            IS(GetSemaphoreFdKHR) || IS(ImportSemaphoreFdKHR) || IS(CreateSwapchainKHR) ||
            IS(AcquireNextImageKHR) || IS(QueuePresentKHR) || IS(DestroySwapchainKHR) ||
            IS(GetMemoryFdKHR) || IS(CreateVideoSessionKHR) || IS(DestroyVideoSessionKHR) ||
            IS(CmdBeginVideoCodingKHR) || IS(CmdDecodeVideoKHR) || IS(CmdEndVideoCodingKHR);
    } else if (op == ALUMINOS_VK_IOC_CALL) {
        struct aluminos_vk_call *c = data;
        c->ret = dispatch(c);
    } else {
        errno = ENOTTY;
        return -1;
    }
    return 0;
}

__attribute__((destructor)) static void verify_closed(void)
{
    assert(device_fd < 0 && live_fd < 0 && !live_device && video_checked && fd_checked);
}
