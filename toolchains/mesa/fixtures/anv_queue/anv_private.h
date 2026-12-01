/* SPDX-License-Identifier: MIT */
/* API doubles for executing the real native queue adapter without a GPU.
 * The target build separately compiles it against the pinned Mesa headers. */
#ifndef ANV_QUEUE_FIXTURE_PRIVATE_H
#define ANV_QUEUE_FIXTURE_PRIVATE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
typedef int VkResult;
enum { VK_SUCCESS, VK_ERROR_UNKNOWN, VK_ERROR_FEATURE_NOT_PRESENT,
       VK_ERROR_OUT_OF_DEVICE_MEMORY, VK_ERROR_DEVICE_LOST, VK_TIMEOUT, VK_NOT_READY, VK_ERROR_OUT_OF_HOST_MEMORY };
enum { VK_SYNC_FEATURE_CPU_WAIT = 16, VK_SYNC_FEATURE_CPU_SIGNAL = 64,
       VK_SYNC_WAIT_COMPLETE = 0, INTEL_ENGINE_CLASS_RENDER = 0, INTEL_ENGINE_CLASS_VIDEO = 2, VK_SYNC_IS_TIMELINE = 1 };
struct vk_device { int unused; };
struct vk_sync_type { unsigned features; };
struct vk_sync { const struct vk_sync_type *type; unsigned flags, signals; uint64_t value; };
struct vk_sync_wait { struct vk_sync *sync; uint64_t wait_value; };
struct vk_sync_signal { struct vk_sync *sync; uint64_t signal_value; };
struct list_head { struct list_head *next, *prev; };
#define list_first_entry(head, type, member) ((type *)((char *)(head)->next - offsetof(type, member)))
#define list_is_empty(head) ((head)->next == (head))
#define list_for_each_entry(type, item, head, member) \
   for (type *item = list_first_entry(head, type, member); &item->member != (head); \
        item = list_first_entry(&item->member, type, member))
struct anv_bo { uint64_t offset, size; void *map; };
struct anv_batch_bo { struct list_head link; struct anv_bo *bo; uint32_t length; };
struct anv_cmd_buffer {
   struct anv_device *device;
   struct list_head batch_bos;
   struct anv_cmd_buffer *companion_rcs_cmd_buffer;
   bool is_companion_rcs_cmd_buffer, chainable;
};
struct aluminos_anv_owner;
struct anv_instance { struct aluminos_anv_owner *native_owner; bool native_worker_access; };
#define SUPPORT_INTEL_INTEGRATED_GPUS 1
struct anv_physical_device { struct anv_instance *instance; struct { bool need_flush; } memory; };
struct anv_device { struct vk_device vk; struct anv_physical_device *physical; struct anv_bo *trivial_batch_bo; };
struct anv_queue_family { unsigned engine_class; };
struct anv_queue { struct anv_device *device; struct anv_queue_family *family; struct vk_sync *sync; uint64_t native_retired, native_last_render; };
struct util_dynarray { void *data; unsigned size; };
#define util_dynarray_num_elements(a, type) ((a)->size / sizeof(type))
#define util_dynarray_element(a, type, i) (&((type *)(a)->data)[i])
#define util_dynarray_foreach(a, type, p) \
   for (type *p = (a)->data; p < (type *)((char *)(a)->data + (a)->size); p++)
struct anv_async_submit {
   struct anv_queue *queue; bool use_companion_rcs;
   struct vk_sync_signal signal;
   struct { VkResult status; void *start, *next; } batch;
   struct util_dynarray batch_bos;
};
struct anv_query_pool { int unused; };
struct anv_utrace_submit { int unused; };
static inline bool anv_cmd_buffer_is_chainable(struct anv_cmd_buffer *cmd) { return cmd->chainable; }
void anv_cmd_buffer_chain_command_buffers(struct anv_cmd_buffer **, uint32_t);
VkResult vk_device_set_lost(struct vk_device *, const char *, ...);
VkResult vk_sync_wait_many(struct vk_device *, uint32_t, const struct vk_sync_wait *, unsigned, uint64_t);
VkResult vk_sync_signal(struct vk_device *, struct vk_sync *, uint64_t);
#endif
