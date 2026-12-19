#define VK_USE_PLATFORM_WAYLAND_KHR
#include <vulkan/vk_icd.h>
#include <vulkan/vk_layer.h>

#include <fcntl.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "aluminos_vk_abi.h"
#include "chain.inc"

#define U64(value) ((uint64_t)(value))
#define PUBLIC __attribute__((visibility("default")))

typedef struct aluminos_vk_dispatchable {
    uintptr_t loader_magic;
    uint64_t kernel_handle;
    int dev_fd;
} Handle;

_Static_assert(sizeof(uintptr_t) == 8, "64-bit Linux ABI");
_Static_assert(offsetof(Handle, loader_magic) == 0, "loader slot");

struct child {
    Handle handle;
    VkCommandPool pool;
    struct child *next;
};

/* Instances own physical devices, devices own queues and command buffers. */
struct owner {
    Handle handle;
    pthread_mutex_t lock;
    struct child *children;
};

static uint64_t raw(const void *object)
{
    const Handle *h = object;
    return h ? h->kernel_handle : 0;
}

static uint64_t float_bits(float value)
{
    uint32_t bits;
    memcpy(&bits, &value, sizeof(bits));
    return bits;
}

static int open_device(void)
{
    int fd = open(ALUMINOS_VK_DEVICE, O_RDWR | O_CLOEXEC);
    if (fd < 0)
        return -1;
    struct aluminos_vk_info info = {0};
    if (ioctl(fd, ALUMINOS_VK_IOC_INFO, &info) < 0 ||
        info.abi_version != ALUMINOS_VK_ABI_VERSION || !(info.flags & ALUMINOS_VK_GPU_READY)) {
        close(fd);
        return -1;
    }
    return fd;
}

static uint64_t invoke(const Handle *h, struct aluminos_vk_call call, bool result)
{
    int fd = h ? h->dev_fd : open_device();
    if (fd < 0)
        return result ? U64(VK_ERROR_INCOMPATIBLE_DRIVER) : 0;
    call.handle = raw(h);
    int status = ioctl(fd, ALUMINOS_VK_IOC_CALL, &call);
    if (!h)
        close(fd);
    if (status < 0)
        return result ? U64(h ? VK_ERROR_DEVICE_LOST : VK_ERROR_INITIALIZATION_FAILED) : 0;
    return call.ret;
}

#define INVOKE(h, name, result, ...) invoke((const Handle *)(h), (struct aluminos_vk_call){ \
    .name_ptr = U64(name), .args = {__VA_ARGS__}, \
    .arg_count = sizeof((uint64_t[]){__VA_ARGS__}) / sizeof(uint64_t)}, result)
#define CALL(h, name, ...) ((VkResult)INVOKE(h, name, true, __VA_ARGS__))
#define VALUE(h, name, ...) INVOKE(h, name, false, __VA_ARGS__)

static struct owner *new_owner(int fd)
{
    struct owner *o = calloc(1, sizeof(*o));
    if (!o)
        return NULL;
    if (pthread_mutex_init(&o->lock, NULL)) {
        free(o);
        return NULL;
    }
    o->handle = (Handle){ICD_LOADER_MAGIC, 0, fd};
    return o;
}

static void release_owner(struct owner *o)
{
    while (o->children) {
        struct child *child = o->children;
        o->children = child->next;
        free(child);
    }
    pthread_mutex_destroy(&o->lock);
    free(o);
}

/* Repeated enumeration and queue queries must preserve the loader's first word. */
static void *intern(struct owner *o, uint64_t id)
{
    if (!id)
        return NULL;
    pthread_mutex_lock(&o->lock);
    struct child *child = o->children;
    while (child && (child->pool || child->handle.kernel_handle != id))
        child = child->next;
    if (!child) {
        child = calloc(1, sizeof(*child));
        if (child) {
            child->handle = (Handle){ICD_LOADER_MAGIC, id, o->handle.dev_fd};
            child->next = o->children;
            o->children = child;
        }
    }
    pthread_mutex_unlock(&o->lock);
    return child;
}

static const VkExtensionProperties wsi[] = {
    { VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_SURFACE_SPEC_VERSION },
    { VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME, VK_KHR_WAYLAND_SURFACE_SPEC_VERSION },
};

static VkResult instance_extensions(const Handle *owner, VkExtensionProperties **list, uint32_t *count)
{
    VkResult r = CALL(owner, "vkEnumerateInstanceExtensionProperties", 0, U64(count), 0);
    if (r != VK_SUCCESS)
        return r;
    *list = calloc((size_t)*count + 2, sizeof(**list));
    if (!*list)
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    r = CALL(owner, "vkEnumerateInstanceExtensionProperties", 0, U64(count), U64(*list));
    if (r != VK_SUCCESS)
        free(*list);
    return r;
}

static bool listed(const VkExtensionProperties *list, uint32_t count, const char *name)
{
    for (uint32_t i = 0; i < count; ++i)
        if (!strcmp(list[i].extensionName, name))
            return true;
    return false;
}

static VkResult enumerate_extensions(const char *layer, uint32_t *count, VkExtensionProperties *out)
{
    if (layer)
        return CALL(NULL, "vkEnumerateInstanceExtensionProperties", U64(layer), U64(count), U64(out));
    VkExtensionProperties *list;
    uint32_t n = 0;
    VkResult r = instance_extensions(NULL, &list, &n);
    if (r != VK_SUCCESS)
        return r;
    for (size_t i = 0; i < 2; ++i)
        if (!listed(list, n, wsi[i].extensionName))
            list[n++] = wsi[i];
    if (out) {
        if (*count < n) {
            n = *count;
            r = VK_INCOMPLETE;
        }
        memcpy(out, list, n * sizeof(*out));
    }
    *count = n;
    free(list);
    return r;
}

static VkResult create_native(struct owner *o, const VkInstanceCreateInfo *info,
                              const VkAllocationCallbacks *alloc)
{
    VkInstanceCreateInfo copy = *info;
    const char **names = NULL;
    for (uint32_t i = 0; i < info->enabledExtensionCount; ++i) {
        const char *name = info->ppEnabledExtensionNames[i];
        if (!listed(wsi, 2, name))
            continue;
        VkExtensionProperties *list;
        uint32_t n = 0;
        VkResult r = instance_extensions(&o->handle, &list, &n);
        if (r != VK_SUCCESS)
            return r;
        names = calloc(info->enabledExtensionCount, sizeof(*names));
        if (!names) {
            free(list);
            return VK_ERROR_OUT_OF_HOST_MEMORY;
        }
        copy.enabledExtensionCount = 0;
        for (uint32_t j = 0; j < info->enabledExtensionCount; ++j) {
            name = info->ppEnabledExtensionNames[j];
            if (!listed(wsi, 2, name) || listed(list, n, name))
                names[copy.enabledExtensionCount++] = name;
        }
        copy.ppEnabledExtensionNames = names;
        free(list);
        break;
    }
    VkResult r = CALL(o, "vkCreateInstance", U64(&copy), U64(alloc), U64(&o->handle.kernel_handle));
    free(names);
    return r;
}

static VkResult entry_vkCreateInstance(const VkInstanceCreateInfo *info,
                                       const VkAllocationCallbacks *alloc, VkInstance *out)
{
    int fd = open_device();
    if (fd < 0)
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    struct owner *o = new_owner(fd);
    if (!o) {
        close(fd);
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    VkResult r = create_native(o, info, alloc);
    if (r != VK_SUCCESS || !raw(o)) {
        release_owner(o);
        close(fd);
        return r == VK_SUCCESS ? VK_ERROR_INITIALIZATION_FAILED : r;
    }
    *out = (VkInstance)o;
    return VK_SUCCESS;
}

static void entry_vkDestroyInstance(VkInstance instance, const VkAllocationCallbacks *alloc)
{
    if (!instance)
        return;
    (void)CALL(instance, "vkDestroyInstance", U64(alloc));
    close(((Handle *)instance)->dev_fd);
    release_owner((void *)instance);
}

static VkResult wrap_physical(VkInstance instance, uint32_t count, VkPhysicalDevice *devices)
{
    for (uint32_t i = 0; i < count; ++i) {
        devices[i] = intern((void *)instance, U64(devices[i]));
        if (!devices[i])
            return VK_ERROR_OUT_OF_HOST_MEMORY;
    }
    return VK_SUCCESS;
}

static VkResult entry_vkEnumeratePhysicalDevices(VkInstance instance, uint32_t *count,
                                                 VkPhysicalDevice *devices)
{
    VkResult r = CALL(instance, "vkEnumeratePhysicalDevices", U64(count), U64(devices));
    if (devices && (r == VK_SUCCESS || r == VK_INCOMPLETE)) {
        VkResult wrapped = wrap_physical(instance, *count, devices);
        if (wrapped != VK_SUCCESS)
            return wrapped;
    }
    return r;
}

static VkResult bridge_vkEnumeratePhysicalDeviceGroups(const char *name, VkInstance instance,
    uint32_t *count, VkPhysicalDeviceGroupProperties *groups)
{
    VkResult r = CALL(instance, name, U64(count), U64(groups));
    if (groups && (r == VK_SUCCESS || r == VK_INCOMPLETE)) {
        for (uint32_t i = 0; i < *count; ++i) {
            VkResult wrapped = wrap_physical(instance, groups[i].physicalDeviceCount,
                                             groups[i].physicalDevices);
            if (wrapped != VK_SUCCESS)
                return wrapped;
        }
    }
    return r;
}

static VkResult entry_vkCreateDevice(VkPhysicalDevice physical, const VkDeviceCreateInfo *info,
                                     const VkAllocationCallbacks *alloc, VkDevice *out)
{
    struct owner *o = new_owner(((Handle *)physical)->dev_fd);
    if (!o)
        return VK_ERROR_OUT_OF_HOST_MEMORY;

    VkDeviceCreateInfo copy = *info;
    const VkBaseInStructure *group = info->pNext;
    while (group && group->sType != VK_STRUCTURE_TYPE_DEVICE_GROUP_DEVICE_CREATE_INFO)
        group = group->pNext;
    VkBaseOutStructure *prefix = NULL;
    VkDeviceGroupDeviceCreateInfo translated;
    VkPhysicalDevice devices[VK_MAX_DEVICE_GROUP_SIZE];
    VkResult r = VK_ERROR_OUT_OF_HOST_MEMORY;
    if (group) {
        translated = *(const VkDeviceGroupDeviceCreateInfo *)group;
        if (translated.physicalDeviceCount > VK_MAX_DEVICE_GROUP_SIZE) {
            release_owner(o);
            return VK_ERROR_INITIALIZATION_FAILED;
        }
        for (uint32_t i = 0; i < translated.physicalDeviceCount; ++i)
            devices[i] = (VkPhysicalDevice)raw(translated.pPhysicalDevices[i]);
        translated.pPhysicalDevices = devices;
        VkBaseOutStructure **tail = &prefix;
        for (const VkBaseInStructure *p = info->pNext; p != group; p = p->pNext) {
            size_t size = chain_size(p->sType);
            if (!size)
                continue;
            VkBaseOutStructure *node = malloc(size);
            if (!node)
                goto done;
            memcpy(node, p, size);
            node->pNext = NULL;
            *tail = node;
            tail = &node->pNext;
        }
        *tail = (VkBaseOutStructure *)&translated;
        copy.pNext = prefix;
    }
    r = CALL(physical, "vkCreateDevice", U64(&copy), U64(alloc), U64(&o->handle.kernel_handle));
done:
    while (prefix && prefix != (void *)&translated) {
        VkBaseOutStructure *node = prefix;
        prefix = node->pNext;
        free(node);
    }
    if (r != VK_SUCCESS || !raw(o)) {
        release_owner(o);
        return r == VK_SUCCESS ? VK_ERROR_INITIALIZATION_FAILED : r;
    }
    *out = (VkDevice)o;
    return VK_SUCCESS;
}

static void entry_vkDestroyDevice(VkDevice device, const VkAllocationCallbacks *alloc)
{
    if (device) {
        (void)CALL(device, "vkDestroyDevice", U64(alloc));
        release_owner((void *)device);
    }
}

static void entry_vkGetDeviceQueue(VkDevice device, uint32_t family, uint32_t index, VkQueue *out)
{
    uint64_t id = 0;
    (void)CALL(device, "vkGetDeviceQueue", family, index, U64(&id));
    *out = intern((void *)device, id);
}

static void entry_vkGetDeviceQueue2(VkDevice device, const VkDeviceQueueInfo2 *info, VkQueue *out)
{
    uint64_t id = 0;
    (void)CALL(device, "vkGetDeviceQueue2", U64(info), U64(&id));
    *out = intern((void *)device, id);
}

static VkResult entry_vkAllocateCommandBuffers(VkDevice device, const VkCommandBufferAllocateInfo *info,
                                               VkCommandBuffer *out)
{
    struct owner *o = (void *)device;
    uint32_t count = info->commandBufferCount;
    uint64_t *ids = calloc(count, sizeof(*ids));
    struct child *list = NULL;
    VkResult r = VK_ERROR_OUT_OF_HOST_MEMORY;
    if (!ids)
        goto failed;
    for (uint32_t i = 0; i < count; ++i) {
        struct child *child = malloc(sizeof(*child));
        if (!child)
            goto failed;
        child->next = list;
        list = child;
    }
    r = CALL(device, "vkAllocateCommandBuffers", U64(info), U64(ids));
    if (r != VK_SUCCESS)
        goto failed;
    pthread_mutex_lock(&o->lock);
    for (uint32_t i = 0; i < count; ++i) {
        struct child *child = list;
        list = child->next;
        child->handle = (Handle){ICD_LOADER_MAGIC, ids[i], o->handle.dev_fd};
        child->pool = info->commandPool;
        child->next = o->children;
        o->children = child;
        out[i] = (VkCommandBuffer)child;
    }
    pthread_mutex_unlock(&o->lock);
    free(ids);
    return VK_SUCCESS;
failed:
    free(ids);
    while (list) {
        struct child *next = list->next;
        free(list);
        list = next;
    }
    memset(out, 0, count * sizeof(*out));
    return r;
}

static void drop_children(struct owner *o, VkCommandPool pool, VkCommandBuffer buffer)
{
    struct child **link = &o->children;
    while (*link) {
        struct child *child = *link;
        if (buffer ? child == (void *)buffer : child->pool == pool) {
            *link = child->next;
            free(child);
            if (buffer)
                break;
        } else {
            link = &child->next;
        }
    }
}

static void entry_vkFreeCommandBuffers(VkDevice device, VkCommandPool pool, uint32_t count,
                                       const VkCommandBuffer *buffers)
{
    struct owner *o = (void *)device;
    while (count) {
        uint64_t ids[64];
        uint32_t n = count < 64 ? count : 64;
        for (uint32_t i = 0; i < n; ++i)
            ids[i] = raw(buffers[i]);
        (void)CALL(device, "vkFreeCommandBuffers", U64(pool), n, U64(ids));
        pthread_mutex_lock(&o->lock);
        for (uint32_t i = 0; i < n; ++i)
            if (buffers[i])
                drop_children(o, pool, buffers[i]);
        pthread_mutex_unlock(&o->lock);
        count -= n;
        buffers += n;
    }
}

static void entry_vkDestroyCommandPool(VkDevice device, VkCommandPool pool,
                                        const VkAllocationCallbacks *alloc)
{
    if (!pool)
        return;
    struct owner *o = (void *)device;
    (void)CALL(device, "vkDestroyCommandPool", U64(pool), U64(alloc));
    pthread_mutex_lock(&o->lock);
    drop_children(o, pool, NULL);
    pthread_mutex_unlock(&o->lock);
}

static VkCommandBuffer *raw_buffers(uint32_t count, const VkCommandBuffer *buffers)
{
    VkCommandBuffer *ids = calloc(count, sizeof(*ids));
    if (ids)
        for (uint32_t i = 0; i < count; ++i)
            ids[i] = (VkCommandBuffer)raw(buffers[i]);
    return ids;
}

static void entry_vkCmdExecuteCommands(VkCommandBuffer buffer, uint32_t count,
                                        const VkCommandBuffer *secondary)
{
    while (count) {
        uint64_t ids[64];
        uint32_t n = count < 64 ? count : 64;
        for (uint32_t i = 0; i < n; ++i)
            ids[i] = raw(secondary[i]);
        (void)CALL(buffer, "vkCmdExecuteCommands", n, U64(ids));
        secondary += n;
        count -= n;
    }
}

static VkResult bridge_vkQueueSubmit(const char *name, VkQueue queue, uint32_t count,
                                     const VkSubmitInfo *src, VkFence fence)
{
    VkSubmitInfo *copy = count ? calloc(count, sizeof(*copy)) : NULL;
    if (count && !copy)
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    VkResult r = VK_ERROR_OUT_OF_HOST_MEMORY;
    for (uint32_t i = 0; i < count; ++i) {
        copy[i] = src[i];
        uint32_t n = src[i].commandBufferCount;
        copy[i].pCommandBuffers = n ? raw_buffers(n, src[i].pCommandBuffers) : NULL;
        if (n && !copy[i].pCommandBuffers)
            goto done;
    }
    r = CALL(queue, name, count, U64(copy), U64(fence));
done:
    for (uint32_t i = 0; i < count; ++i)
        free((void *)copy[i].pCommandBuffers);
    free(copy);
    return r;
}

static VkResult bridge_vkQueueSubmit2(const char *name, VkQueue queue, uint32_t count,
                                      const VkSubmitInfo2 *src, VkFence fence)
{
    VkSubmitInfo2 *copy = count ? calloc(count, sizeof(*copy)) : NULL;
    if (count && !copy)
        return VK_ERROR_OUT_OF_HOST_MEMORY;
    VkResult r = VK_ERROR_OUT_OF_HOST_MEMORY;
    for (uint32_t i = 0; i < count; ++i) {
        copy[i] = src[i];
        uint32_t n = src[i].commandBufferInfoCount;
        VkCommandBufferSubmitInfo *commands = n ? calloc(n, sizeof(*commands)) : NULL;
        copy[i].pCommandBufferInfos = commands;
        if (n && !commands)
            goto done;
        for (uint32_t j = 0; j < n; ++j) {
            commands[j] = src[i].pCommandBufferInfos[j];
            commands[j].commandBuffer = (VkCommandBuffer)raw(commands[j].commandBuffer);
        }
    }
    r = CALL(queue, name, count, U64(copy), U64(fence));
done:
    for (uint32_t i = 0; i < count; ++i)
        free((void *)copy[i].pCommandBufferInfos);
    free(copy);
    return r;
}

static uint64_t raw_object(VkObjectType type, uint64_t id)
{
    switch (type) {
    case VK_OBJECT_TYPE_INSTANCE:
    case VK_OBJECT_TYPE_PHYSICAL_DEVICE:
    case VK_OBJECT_TYPE_DEVICE:
    case VK_OBJECT_TYPE_QUEUE:
    case VK_OBJECT_TYPE_COMMAND_BUFFER:
        return raw((void *)id);
    default:
        return id;
    }
}

static VkResult entry_vkSetDebugUtilsObjectNameEXT(VkDevice device, const VkDebugUtilsObjectNameInfoEXT *info)
{
    VkDebugUtilsObjectNameInfoEXT copy = *info;
    copy.objectHandle = raw_object(copy.objectType, copy.objectHandle);
    return CALL(device, "vkSetDebugUtilsObjectNameEXT", U64(&copy));
}

static VkResult entry_vkSetDebugUtilsObjectTagEXT(VkDevice device, const VkDebugUtilsObjectTagInfoEXT *info)
{
    VkDebugUtilsObjectTagInfoEXT copy = *info;
    copy.objectHandle = raw_object(copy.objectType, copy.objectHandle);
    return CALL(device, "vkSetDebugUtilsObjectTagEXT", U64(&copy));
}

struct procedure {
    const char *name;
    PFN_vkVoidFunction fn;
    enum aluminos_vk_scope scope;
    bool extension;
};

static PFN_vkVoidFunction entry_vkGetInstanceProcAddr(VkInstance, const char *);
static PFN_vkVoidFunction entry_vkGetDeviceProcAddr(VkDevice, const char *);
#include "entries.inc"

static VkBool32 wayland_presentation(VkPhysicalDevice gpu, uint32_t family, struct wl_display *display)
{
    if (!gpu || !display)
        return VK_FALSE;
    uint32_t count = 0;
    entry_vkGetPhysicalDeviceQueueFamilyProperties(gpu, &count, NULL);
    if (family >= count)
        return VK_FALSE;
    count = family + 1;
    VkQueueFamilyProperties *queues = calloc(count, sizeof(*queues));
    if (!queues)
        return VK_FALSE;
    entry_vkGetPhysicalDeviceQueueFamilyProperties(gpu, &count, queues);
    VkBool32 result = family < count && queues[family].queueCount &&
                      (queues[family].queueFlags & VK_QUEUE_GRAPHICS_BIT);
    free(queues);
    return result;
}

static int compare_name(const void *name, const void *entry)
{
    return strcmp(name, ((const struct procedure *)entry)->name);
}

static PFN_vkVoidFunction lookup(const Handle *h, const char *name, enum aluminos_vk_scope scope)
{
    if (!name)
        return NULL;
    const struct procedure *p = bsearch(name, procedures, sizeof(procedures) / sizeof(*p),
                                        sizeof(*p), compare_name);
    if (!p || (scope != ALUMINOS_VK_INSTANCE && scope != p->scope))
        return NULL;
    if (p->fn == (PFN_vkVoidFunction)entry_vkEnumerateInstanceExtensionProperties)
        return (PFN_vkVoidFunction)enumerate_extensions;
    if (p->extension) {
        if (!h)
            return NULL;
        if (p->fn == (PFN_vkVoidFunction)entry_vkGetPhysicalDeviceWaylandPresentationSupportKHR)
            return (PFN_vkVoidFunction)wayland_presentation;
        struct aluminos_vk_has_proc query = {
            .handle = h->kernel_handle, .name_ptr = U64(p->name), .scope = p->scope,
        };
        if (ioctl(h->dev_fd, ALUMINOS_VK_IOC_HAS_PROC, &query) < 0 || query.supported != 1)
            return NULL;
    }
    return p->fn;
}

static PFN_vkVoidFunction entry_vkGetInstanceProcAddr(VkInstance instance, const char *name)
{
    return lookup((const Handle *)instance, name, instance ? ALUMINOS_VK_INSTANCE : ALUMINOS_VK_GLOBAL);
}

static PFN_vkVoidFunction entry_vkGetDeviceProcAddr(VkDevice device, const char *name)
{
    return device ? lookup((const Handle *)device, name, ALUMINOS_VK_DEVICE_SCOPE) : NULL;
}

PUBLIC VkResult vk_icdNegotiateLoaderICDInterfaceVersion(uint32_t *version)
{
    if (!version)
        return VK_ERROR_INCOMPATIBLE_DRIVER;
    if (*version > 5)
        *version = 5;
    return VK_SUCCESS;
}

PUBLIC PFN_vkVoidFunction vk_icdGetInstanceProcAddr(VkInstance instance, const char *name)
{
    return entry_vkGetInstanceProcAddr(instance, name);
}

PUBLIC PFN_vkVoidFunction vk_icdGetPhysicalDeviceProcAddr(VkInstance instance, const char *name)
{
    return instance ? lookup((const Handle *)instance, name, ALUMINOS_VK_PHYSICAL_DEVICE) : NULL;
}
