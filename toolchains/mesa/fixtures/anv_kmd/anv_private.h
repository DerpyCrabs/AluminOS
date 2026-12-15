/* SPDX-License-Identifier: MIT */
/* API doubles for the actual KMD adapter; target compilation uses real Mesa. */
#ifndef ANV_KMD_FIXTURE_PRIVATE_H
#define ANV_KMD_FIXTURE_PRIVATE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
typedef int VkResult;
enum {VK_SUCCESS,VK_ERROR_UNKNOWN,VK_ERROR_FEATURE_NOT_PRESENT,
      VK_ERROR_OUT_OF_DEVICE_MEMORY,VK_ERROR_DEVICE_LOST,VK_ERROR_MEMORY_MAP_FAILED};
enum intel_kmd_type { INTEL_KMD_TYPE_ALUMINOS = 3 };
struct intel_memory_class_instance { unsigned klass,instance; };
struct vk_device { unsigned lost; };
struct anv_instance { struct aluminos_anv_owner *native_owner; };
struct anv_physical_device {
   struct anv_instance *instance;
   struct { struct { uint64_t addr,size; } null_initialized_heap; } va;
};
struct anv_device {
   struct vk_device vk; struct { enum intel_kmd_type kmd_type; } *info;
   struct anv_physical_device *physical;
};
struct anv_bo { uint32_t gem_handle; uint64_t offset,actual_size; };
static inline struct anv_bo *anv_bo_get_real(struct anv_bo *bo){return bo;}
enum anv_vm_bind_op {ANV_VM_BIND,ANV_VM_UNBIND,ANV_VM_UNBIND_ALL};
enum anv_vm_bind_flags {ANV_VM_BIND_FLAG_NONE=0,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE=1};
struct anv_vm_bind {struct anv_bo *bo; uint64_t address,bo_offset,size; enum anv_vm_bind_op op;};
struct anv_sparse_submission {
   void *queue; struct anv_vm_bind *binds; int binds_len,binds_capacity;
   uint32_t wait_count,signal_count;
};
struct anv_queue; struct vk_sync_wait; struct anv_cmd_buffer;
struct vk_sync_signal; struct anv_query_pool; struct anv_utrace_submit;
struct anv_async_submit;
VkResult vk_device_set_lost(struct vk_device *,const char *,...);
enum anv_bo_alloc_flags {
   ANV_BO_ALLOC_32BIT_ADDRESS = 1u << 0,
   ANV_BO_ALLOC_MAPPED = 1u << 1,
   ANV_BO_ALLOC_HOST_COHERENT = 1u << 2,
   ANV_BO_ALLOC_CAPTURE = 1u << 3,
   ANV_BO_ALLOC_FIXED_ADDRESS = 1u << 4,
   ANV_BO_ALLOC_CLIENT_VISIBLE_ADDRESS = 1u << 5,
   ANV_BO_ALLOC_AUX_TT_ALIGNED = 1u << 6,
   ANV_BO_ALLOC_NO_LOCAL_MEM = 1u << 7,
   ANV_BO_ALLOC_DESCRIPTOR_POOL = 1u << 8,
   ANV_BO_ALLOC_HOST_CACHED = 1u << 9,
   ANV_BO_ALLOC_DYNAMIC_VISIBLE_POOL = 1u << 10,
   ANV_BO_ALLOC_INTERNAL = 1u << 11,
   ANV_BO_ALLOC_SLAB_PARENT = 1u << 12,
   ANV_BO_ALLOC_NULL_INITIALIZED_HEAP = 1u << 13,
   ANV_BO_ALLOC_AUX_CCS = 1u << 14,
   ANV_BO_ALLOC_SCANOUT = 1u << 15
};
struct anv_kmd_backend {
   
   uint32_t (*gem_create)(struct anv_device *device,
                          const struct intel_memory_class_instance **regions,
                          uint16_t num_regions, uint64_t size,
                          enum anv_bo_alloc_flags alloc_flags,
                          uint64_t *actual_size);
   uint32_t (*gem_create_userptr)(struct anv_device *device, void *mem, uint64_t size);
   void (*gem_close)(struct anv_device *device, struct anv_bo *bo);
   
   void *(*gem_mmap)(struct anv_device *device, struct anv_bo *bo,
                     uint64_t offset, uint64_t size, void *placed_addr);

   
   VkResult (*vm_bind)(struct anv_device *device,
                       struct anv_sparse_submission *submit,
                       enum anv_vm_bind_flags flags);

   
   VkResult (*vm_bind_bo)(struct anv_device *device, struct anv_bo *bo);
   VkResult (*vm_unbind_bo)(struct anv_device *device, struct anv_bo *bo);

   
   VkResult (*queue_exec_locked)(struct anv_queue *queue,
                                 uint32_t wait_count,
                                 const struct vk_sync_wait *waits,
                                 uint32_t cmd_buffer_count,
                                 struct anv_cmd_buffer **cmd_buffers,
                                 uint32_t signal_count,
                                 const struct vk_sync_signal *signals,
                                 struct anv_query_pool *perf_query_pool,
                                 uint32_t perf_query_pass,
                                 struct anv_utrace_submit *utrace_submit);
   
   VkResult (*queue_exec_async)(struct anv_async_submit *submit,
                                uint32_t wait_count,
                                const struct vk_sync_wait *waits,
                                uint32_t signal_count,
                                const struct vk_sync_signal *signals);
   uint32_t (*bo_alloc_flags_to_bo_flags)(struct anv_device *device,
                                          enum anv_bo_alloc_flags alloc_flags);
};
#endif
