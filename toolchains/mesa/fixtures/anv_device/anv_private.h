/* SPDX-License-Identifier: MIT */
/* API doubles; the target build compiles against pinned Mesa/Vulkan headers. */
#ifndef ANV_DEVICE_FIXTURE_PRIVATE_H
#define ANV_DEVICE_FIXTURE_PRIVATE_H
#define ALUMINOS_ANV_NATIVE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "anv_native_memory.h"
#define container_of(ptr,type,member) ((type *)((char *)(ptr)-offsetof(type,member)))
typedef int VkResult;
enum { VK_SUCCESS, VK_ERROR_INITIALIZATION_FAILED, VK_ERROR_DEVICE_LOST };
enum { VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO };
typedef struct {unsigned sType,flags,queueFamilyIndex,queueCount; const float *pQueuePriorities;} VkDeviceQueueCreateInfo;
typedef struct {unsigned sType,flags,queueCreateInfoCount; const VkDeviceQueueCreateInfo *pQueueCreateInfos;} VkDeviceCreateInfo;
enum {INTEL_KMD_TYPE_ALUMINOS=3};
struct vk_device {unsigned lost;};
enum { VK_IMAGE_CREATE_SPARSE_BINDING_BIT=1, VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT=2,
       VK_IMAGE_CREATE_SPARSE_ALIASED_BIT=4, VK_IMAGE_CREATE_PROTECTED_BIT=2048,
       VK_IMAGE_TILING_OPTIMAL=0, VK_IMAGE_TILING_LINEAR=1 };
struct vk_image {uint64_t create_flags,external_handle_types;unsigned tiling;};
struct anv_instance {struct aluminos_anv_owner *native_owner;};
struct anv_physical_device {struct anv_instance *instance;};
struct anv_device {
   struct vk_device vk;
   struct {int kmd_type;} *info;
   struct anv_physical_device *physical;
};
VkResult vk_device_set_lost(struct vk_device *,const char *,...);
#endif
