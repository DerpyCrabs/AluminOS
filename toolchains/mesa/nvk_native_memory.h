/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_MEMORY_H
#define ALUMINOS_NVK_NATIVE_MEMORY_H
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include "vulkan/vulkan_core.h"
struct nvkmd_dev;
struct nvkmd_pdev;
struct nvkmd_mem;
struct aluminos_nvk_direct_info {uint32_t width,height,row_bytes,block_height;uint64_t size;};
struct aluminos_nvk_identity {
   uint32_t chipset, device_id, revision, domain, bus, device, function;
   uint32_t classes[6];
};
/* Describes firmware policy only; no compressed-allocation capability yet. */
struct aluminos_nvk_compression {
   uint32_t mode, flags, page_size, page_shift, ltc_count, lts_per_ltc, ram_type, reserved;
   uint64_t l2_cache_bytes;
};
#ifdef __cplusplus
static_assert(sizeof(struct aluminos_nvk_compression)==40,"native compression ABI");
static_assert(offsetof(struct aluminos_nvk_compression,l2_cache_bytes)==32,"native compression ABI offset");
#else
_Static_assert(sizeof(struct aluminos_nvk_compression)==40,"native compression ABI");
_Static_assert(offsetof(struct aluminos_nvk_compression,l2_cache_bytes)==32,"native compression ABI offset");
#endif
struct aluminos_nvk_render_info {
   uint8_t name[64];
   uint32_t sm, tpc_count, mp_per_tpc, max_warps_per_mp, gpc_count;
   struct aluminos_nvk_identity identity;
   struct { uint64_t physical, heap, free, mappable; } memory;
   uint64_t native_heap;
   struct aluminos_nvk_compression compression;
};
/* Synchronous borrowed owner. Callbacks must not unwind across C. CPU mappings
 * stay valid until free; command and host accesses obey Vulkan synchronization. */
struct aluminos_nvk_memory {
   uint64_t id, va, size;
   void *cpu;
};
struct aluminos_nvk_scanout_info {
   uint32_t width, height, pitch, format;
   uint64_t size;
};
struct aluminos_nvk_va { uint64_t id, address; };
struct aluminos_nvk_exec {
   uint64_t address;
   uint32_t bytes;
   uint8_t incomplete, no_prefetch;
};
struct aluminos_nvk_completion_event;
struct aluminos_nvk_event_handle {void *owner;const struct aluminos_nvk_completion_event *ops;};
/* Independent retained IRQ notification lease; caller releases through ops.
 * Shared GPU/display IRQ prompts separate authoritative receipt checks. */
VkResult aluminos_nvk_restore_queue(VkQueue handle);
VkResult aluminos_nvk_completion_acquire(struct nvkmd_dev *,struct aluminos_nvk_event_handle *);
struct aluminos_nvk_memory_ops {
   VkResult (*allocate)(void *, uint64_t, uint64_t, struct aluminos_nvk_memory *);
   VkResult (*free)(void *, uint64_t);
   VkResult (*execute)(void *, const struct aluminos_nvk_exec *, uint32_t);
   VkResult (*allocate_va)(void *, uint64_t, uint64_t, uint8_t, uint64_t, struct aluminos_nvk_va *);
   VkResult (*bind_va)(void *, uint64_t, uint64_t, uint64_t, uint64_t, uint64_t);
   VkResult (*free_va)(void *, uint64_t);
   VkResult (*allocate_vram)(void *, uint64_t, uint64_t, struct aluminos_nvk_memory *);
   VkResult (*sysmem_budget)(void *, uint64_t *, uint64_t *);
   VkResult (*memory_budget)(void *, uint64_t *, uint64_t *);
   VkResult (*scanout_info)(void *, struct aluminos_nvk_scanout_info *);
   VkResult (*acquire_scanout)(void *, struct aluminos_nvk_memory *);
   VkResult (*present_scanout)(void *, uint64_t, uint64_t *);
   VkResult (*begin_scanout)(void *, uint64_t);
   VkResult (*poll_scanout)(void *, uint64_t, uint64_t *);
   /* Commands/resources retained through successful poll; VK_NOT_READY does
    * not authorize reuse. Receipts are monotonic, never recycled by the owner.
    * execute_begin may return VK_NOT_READY for capacity pressure: output receipt
    * must be zero, no work is enqueued and the caller retains all ownership.
    * Accepted GR receipts complete in submission order; up to eight may be live.
    * NVDEC and GR/NVDEC transitions remain drained by the adapter. */
   VkResult (*execute_begin)(void *, const struct aluminos_nvk_exec *, uint32_t, uint64_t *);
   VkResult (*execute_poll)(void *, uint64_t);
   VkResult (*output_count)(void *, uint32_t *);
   VkResult (*output_info)(void *, uint32_t, struct aluminos_nvk_scanout_info *);
   VkResult (*acquire_output)(void *, uint32_t, struct aluminos_nvk_memory *);
   /* Independent hardware receipts; never compare GR and NVDEC serials. */
   VkResult (*video_class)(void *, uint32_t *);
   VkResult (*video_begin)(void *, const struct aluminos_nvk_exec *, uint32_t, uint64_t *);
   VkResult (*video_poll)(void *, uint64_t);
   VkResult (*begin_scanout_mode)(void *, uint64_t, uint32_t);
   VkResult (*allocate_tiled)(void *, uint64_t, uint64_t, uint8_t, uint16_t, struct aluminos_nvk_memory *);
   /* Persistent mappings and exclusive generation-tagged producer leases.
    * pool_open advertises slot count; import/free/close require idle VM.
    * acquire/begin/poll never mutate VM mappings or drain GR work.
    * Cancellation drains producers before revoking their write permission.
    * Importing an active slot grants no producer write permission. */
   VkResult (*pool_open)(void *, uint32_t, uint64_t *, uint32_t *);
   VkResult (*pool_import)(void *, uint64_t, uint32_t, struct aluminos_nvk_memory *);
   VkResult (*pool_acquire)(void *, uint64_t, uint64_t *, uint32_t *);
   VkResult (*pool_begin)(void *, uint64_t, uint32_t);
   VkResult (*pool_poll)(void *, uint64_t, uint64_t *);
   VkResult (*pool_cancel)(void *, uint64_t);
   VkResult (*pool_close)(void *, uint64_t);
   /* Optional noncoherent CPU-visible VRAM allocation. Freed by free. */
   VkResult (*allocate_cpu_vram)(void *, uint64_t, uint64_t, struct aluminos_nvk_memory *);
   VkResult (*direct_register)(void *,uint32_t,uint64_t,const struct aluminos_nvk_direct_info *,uint32_t *);
   VkResult (*direct_begin)(void *,uint32_t,uint32_t,uint32_t);
   VkResult (*direct_poll)(void *,uint32_t,uint64_t *);
   VkResult (*direct_unregister)(void *,uint32_t);
   VkResult (*completion_event)(void *,uint32_t,struct aluminos_nvk_event_handle *);
   VkResult (*service_irq)(void *,uint32_t *);
   /* Engine completion only; execute_poll still owns FIFO retirement. */
   VkResult (*execute_ready)(void *,uint64_t);
   /* Coherent kernel-cookie watermarks: retired <= ready <= issued. Shared
    * owner submissions may advance issued beyond this device's own cookies. */
   VkResult (*execute_progress)(void *,uint64_t *,uint64_t *,uint64_t *);
};
struct nvkmd_mem;
/* Caller retains memory until successful unregister, completes producers before
 * begin, and excludes writes until a later flip has retired the displayed image. */
VkResult aluminos_nvk_direct_register(struct nvkmd_mem *,uint32_t,const struct aluminos_nvk_direct_info *,uint32_t *);
VkResult aluminos_nvk_direct_begin(struct nvkmd_dev *,uint32_t,uint32_t,VkPresentModeKHR);
VkResult aluminos_nvk_direct_poll(struct nvkmd_dev *,uint32_t,uint64_t *);
VkResult aluminos_nvk_direct_unregister(struct nvkmd_dev *,uint32_t);
VkResult aluminos_nvk_pool_open(struct nvkmd_dev *,uint32_t,uint64_t *,uint32_t *);
VkResult aluminos_nvk_import_window_memory(struct nvkmd_dev *,struct nvkmd_mem *,struct nvkmd_mem **);
VkResult aluminos_nvk_pool_import(struct nvkmd_dev *,uint64_t,uint32_t,struct nvkmd_mem **);
VkResult aluminos_nvk_pool_acquire(struct nvkmd_dev *,uint64_t,uint64_t *,uint32_t *);
VkResult aluminos_nvk_pool_begin(struct nvkmd_dev *,uint64_t,uint32_t);
VkResult aluminos_nvk_pool_poll(struct nvkmd_dev *,uint64_t,uint64_t *);
VkResult aluminos_nvk_pool_cancel(struct nvkmd_dev *,uint64_t);
VkResult aluminos_nvk_pool_close(struct nvkmd_dev *,uint64_t);

VkResult aluminos_nvk_video_class(struct nvkmd_dev *, uint32_t *);
VkResult aluminos_nvk_output_count(struct nvkmd_dev *, uint32_t *);
VkResult aluminos_nvk_output_info(struct nvkmd_dev *, uint32_t, struct aluminos_nvk_scanout_info *);
VkResult aluminos_nvk_acquire_output(struct nvkmd_dev *, uint32_t, struct nvkmd_mem **);
VkResult aluminos_nvk_scanout_info(struct nvkmd_dev *, struct aluminos_nvk_scanout_info *);
VkResult aluminos_nvk_acquire_scanout(struct nvkmd_dev *, struct nvkmd_mem **);
VkResult aluminos_nvk_present_scanout(struct nvkmd_mem *, uint64_t *);
VkResult aluminos_nvk_begin_scanout(struct nvkmd_mem *);
VkResult aluminos_nvk_begin_scanout_mode(struct nvkmd_mem *, VkPresentModeKHR);
VkResult aluminos_nvk_poll_scanout(struct nvkmd_mem *, uint64_t *);
/* Memory portion of nvkmd only; this does not create a Vulkan physical device. */
VkResult aluminos_nvk_enable_async(struct nvkmd_dev *);
/* Observation only: newest live serial and sum of references for all live
 * submissions. Never polls or retires hardware. For lifetime qualification. */
VkResult aluminos_nvk_pending_submission(struct nvkmd_dev *, uint64_t *, uint64_t *);
struct nvkmd_dev *aluminos_nvk_memory_device(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
/* Physical description outlives every logical device. The borrowed native
 * owner must remain alive until this physical device is destroyed. */
struct nvkmd_pdev *aluminos_nvk_physical_device(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
bool aluminos_nvk_memory_qualification(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
#endif
