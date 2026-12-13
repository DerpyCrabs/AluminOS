/* SPDX-License-Identifier: MIT */
#pragma once
/* Minimal Mesa runtime ABI for testing the real native WSI dispatch on a
 * runner CPU. GPU allocation/submission is injected, not simulated success. */
#include <vulkan/vulkan.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <threads.h>
struct vk_instance {unsigned unused;};
struct vk_device_dispatch_table {
   PFN_vkQueueSubmit QueueSubmit;
   PFN_vkCreateFence CreateFence;
   PFN_vkDestroyFence DestroyFence;
   PFN_vkGetFenceStatus GetFenceStatus;
   PFN_vkWaitForFences WaitForFences;
   PFN_vkResetFences ResetFences;
};
struct nvkmd_dev {unsigned unused;};
struct vk_physical_device {struct vk_instance *instance;};
struct vk_device {
   struct vk_physical_device *physical;
   VkAllocationCallbacks alloc;
   struct vk_device_dispatch_table dispatch_table;
   bool lost;
};
struct nvk_physical_device {struct {struct vk_instance *instance;} vk;};
struct nvk_device {struct vk_device vk; struct nvk_physical_device physical; struct nvkmd_dev *nvkmd;};
struct vk_queue {struct {struct vk_device *device;} base;};
struct vk_sync {unsigned signals;};
struct vk_semaphore {struct {struct vk_device *device;} base; VkSemaphoreType type; struct vk_sync sync;};
struct vk_fence {struct {struct vk_device *device;} base; struct vk_sync sync;};
static inline struct vk_device *vk_device_from_handle(VkDevice h) {return (void *)h;}
static inline struct nvk_device *nvk_device_from_handle(VkDevice h) {return (void *)h;}
static inline struct nvk_physical_device *nvk_device_physical_mut(struct nvk_device *d) {return &d->physical;}
static inline VkInstance vk_instance_to_handle(struct vk_instance *i) {return (VkInstance)i;}
static inline VkDevice vk_device_to_handle(struct vk_device *d) {return (VkDevice)d;}
static inline struct vk_queue *vk_queue_from_handle(VkQueue q) {return (void *)q;}
static inline struct vk_semaphore *vk_semaphore_from_handle(VkSemaphore s) {return (void *)(uintptr_t)s;}
static inline struct vk_fence *vk_fence_from_handle(VkFence f) {return (void *)(uintptr_t)f;}
static inline struct vk_sync *vk_semaphore_get_active_sync(struct vk_semaphore *s) {return &s->sync;}
static inline struct vk_sync *vk_fence_get_active_sync(struct vk_fence *f) {return &f->sync;}
static inline VkResult vk_sync_signal(struct vk_device *d,struct vk_sync *s,uint64_t value) {
   (void)value; if (d->lost) return VK_ERROR_DEVICE_LOST; s->signals++; return VK_SUCCESS;
}
static inline bool vk_device_is_lost(struct vk_device *d) {return d->lost;}
static inline void vk_device_set_lost(struct vk_device *d,const char *message) {(void)message; d->lost=true;}
static inline void *vk_zalloc(const VkAllocationCallbacks *a,size_t n,size_t align,VkSystemAllocationScope scope) {
   void *p=a->pfnAllocation(a->pUserData,n,align,scope); if (p) memset(p,0,n); return p;
}
static inline void vk_free(const VkAllocationCallbacks *a,void *p) {a->pfnFree(a->pUserData,p);}
