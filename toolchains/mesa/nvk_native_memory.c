/* SPDX-License-Identifier: MIT */
#include "nvk_native_memory.h"
#include "nvk_native_sync.h"
#include "nvkmd/nvkmd.h"
#include <stdlib.h>
#include <stdio.h>

struct native_device {
   struct nvkmd_dev base;
   struct nvkmd_pdev physical;
   void *owner;
   struct aluminos_nvk_memory_ops callbacks;
   bool lost;
   uint32_t contexts;
};
struct native_memory {
   struct nvkmd_mem base;
   struct nvkmd_va address;
   struct aluminos_nvk_memory allocation;
};
static struct native_device *device(struct nvkmd_dev *d) { return (struct native_device *)d; }
static struct native_memory *memory(struct nvkmd_mem *m) { return (struct native_memory *)m; }
static void free_memory(struct nvkmd_mem *m)
{
   struct native_device *d = device(m->dev);
   if (d->callbacks.free(d->owner, memory(m)->allocation.id) != VK_SUCCESS)
      d->lost = true; /* GPU owner retains/quarantines backing on failure. */
   simple_mtx_destroy(&m->map_mutex);
   free(memory(m));
}
static VkResult map_memory(struct nvkmd_mem *m, struct vk_object_base *log,
                          enum nvkmd_mem_map_flags flags, void *fixed, void **out)
{
   if (device(m->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (!(m->flags & NVKMD_MEM_CAN_MAP) || fixed || (flags & NVKMD_MEM_MAP_FIXED))
      return VK_ERROR_MEMORY_MAP_FAILED;
   *out = memory(m)->allocation.cpu;
   return VK_SUCCESS;
}
static void unmap_memory(struct nvkmd_mem *m, enum nvkmd_mem_map_flags flags, void *map)
{
   /* The native allocation retains its CPU mapping. nvkmd owns map refcounts. */
   assert(map == memory(m)->allocation.cpu);
}
static VkResult overmap_memory(struct nvkmd_mem *m, struct vk_object_base *log,
                              enum nvkmd_mem_map_flags flags, void *map)
{ return VK_ERROR_FEATURE_NOT_PRESENT; }
static VkResult export_memory(struct nvkmd_mem *m, struct vk_object_base *log, int *fd)
{ return VK_ERROR_FEATURE_NOT_PRESENT; }
static uint32_t log_handle(struct nvkmd_mem *m) { return (uint32_t)memory(m)->allocation.id; }
static const struct nvkmd_mem_ops memory_ops = {
   .free = free_memory, .map = map_memory, .unmap = unmap_memory,
   .overmap = overmap_memory, .export_dma_buf = export_memory, .log_handle = log_handle,
};
static VkResult allocate_memory(struct nvkmd_dev *dev, struct vk_object_base *log,
                               uint64_t size, uint64_t alignment, enum nvkmd_mem_flags flags,
                               struct nvkmd_mem **out)
{
   struct native_device *d = device(dev);
   *out = NULL;
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   /* This backend currently exposes pinned coherent sysmem, never fake VRAM. */
   if (flags & ~(NVKMD_MEM_LOCAL | NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   if (!size || size > UINT64_MAX - 4095 || (alignment && (alignment & (alignment - 1))))
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   size = (size + 4095) & ~UINT64_C(4095);
   if (alignment < 4096) alignment = 4096;
   struct native_memory *m = calloc(1, sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result = d->callbacks.allocate(d->owner, size, alignment, &m->allocation);
   if (result != VK_SUCCESS) { free(m); return result; }
   if (!m->allocation.id || !m->allocation.cpu || m->allocation.size != size ||
       !m->allocation.va || m->allocation.va % alignment) {
      d->callbacks.free(d->owner, m->allocation.id);
      free(m); d->lost = true; return VK_ERROR_DEVICE_LOST;
   }
   nvkmd_mem_init(dev, &m->base, &memory_ops,
                 (flags & NVKMD_MEM_CAN_MAP) | NVKMD_MEM_GART | NVKMD_MEM_COHERENT, size, 4096);
   /* Implicit address belongs to this allocation; only free_memory releases it.
    * Independent VA/alias operations are not exposed by this memory device. */
   m->address = (struct nvkmd_va) { .dev = dev, .addr = m->allocation.va, .size_B = size,
                                  .flags = NVKMD_VA_GART };
   m->base.va = &m->address;
   *out = &m->base;
   return VK_SUCCESS;
}
/* The first native queue is synchronous: exec returns after the GR fence and
 * FIFO drain. No pending CPU batch is hidden behind flush/sync. */
static VkResult context_sync(struct nvkmd_ctx *ctx, struct vk_object_base *log)
{ return device(ctx->dev)->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS; }
static VkResult context_wait(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct vk_sync_wait *waits)
{
   if (device(ctx->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (count && !waits) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++)
      if (!waits[i].sync || waits[i].sync->type != &aluminos_nvk_sync_type || waits[i].wait_value)
         return VK_ERROR_FEATURE_NOT_PRESENT;
   for (uint32_t i = 0; i < count; i++) {
      VkResult result = vk_sync_wait(NULL, waits[i].sync, 0, VK_SYNC_WAIT_COMPLETE, UINT64_MAX);
      if (result != VK_SUCCESS) return result;
   }
   return VK_SUCCESS;
}
static VkResult context_signal(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                               uint32_t count, const struct vk_sync_signal *signals)
{
   if (device(ctx->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (count && !signals) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++)
      if (!signals[i].sync || signals[i].sync->type != &aluminos_nvk_sync_type || signals[i].signal_value)
         return VK_ERROR_FEATURE_NOT_PRESENT;
   /* Synchronous exec already observed both hardware fence and FIFO drain. */
   for (uint32_t i = 0; i < count; i++) {
      VkResult result = vk_sync_signal(NULL, signals[i].sync, 0);
      if (result != VK_SUCCESS) return result;
   }
   return VK_SUCCESS;
}
static VkResult context_bind(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_bind *binds)
{ return count ? VK_ERROR_FEATURE_NOT_PRESENT : context_sync(ctx, log); }
static VkResult context_exec(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_exec *execs)
{
   struct native_device *d = device(ctx->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!count) return VK_SUCCESS;
   if (!execs || count > 510 || execs[count - 1].incomplete) return VK_ERROR_UNKNOWN;
   struct aluminos_nvk_exec pushes[510];
   struct nvkmd_mem *references[510];
   uint32_t acquired = 0;
   VkResult result = VK_ERROR_UNKNOWN;
   /* Check the whole batch before calling the hardware owner. References stay
    * live across submission and are released only after completion or failure. */
   for (uint32_t i = 0; i < count; i++) {
      const struct nvkmd_ctx_exec *e = &execs[i];
      if (!e->size_B || (e->addr | e->size_B) & 3 ||
          e->addr >= (UINT64_C(1) << 40) || e->size_B > (UINT64_C(1) << 40) - e->addr)
         goto finish;
      uint64_t offset;
      struct nvkmd_mem *m = nvkmd_dev_lookup_mem_by_va(ctx->dev, e->addr, &offset);
      if (!m) goto finish;
      references[acquired++] = m;
      if (e->size_B > m->size_B - offset) goto finish;
      pushes[i] = (struct aluminos_nvk_exec) { .address = e->addr, .bytes = e->size_B,
                                              .incomplete = e->incomplete, .no_prefetch = e->no_prefetch };
   }
   result = d->callbacks.execute(d->owner, pushes, count);
   if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
finish:
   for (uint32_t i = 0; i < acquired; i++) nvkmd_mem_unref(references[i]);
   return result;
}
static void context_destroy(struct nvkmd_ctx *ctx)
{
   assert(device(ctx->dev)->contexts > 0);
   device(ctx->dev)->contexts--; free(ctx);
}
static const struct nvkmd_ctx_ops context_ops = {
   .destroy = context_destroy, .wait = context_wait, .exec = context_exec,
   .bind = context_bind, .signal = context_signal, .flush = context_sync, .sync = context_sync,
};
static VkResult create_context(struct nvkmd_dev *dev, struct vk_object_base *log,
                              enum nvkmd_engines engines, struct nvkmd_ctx **out)
{
   *out = NULL;
   if (device(dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (!engines || (engines & ~(NVKMD_ENGINE_3D | NVKMD_ENGINE_COMPUTE | NVKMD_ENGINE_COPY))) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct nvkmd_ctx *ctx = calloc(1, sizeof(*ctx));
   if (!ctx) return VK_ERROR_OUT_OF_HOST_MEMORY;
   ctx->ops = &context_ops; ctx->dev = dev;
   device(dev)->contexts++; *out = ctx; return VK_SUCCESS;
}
static void destroy_device(struct nvkmd_dev *dev)
{
   assert(list_is_empty(&dev->mems) && device(dev)->contexts == 0);
   simple_mtx_destroy(&dev->mems_mutex); free(device(dev));
}
static const struct nvkmd_dev_ops device_ops = { .destroy = destroy_device, .alloc_mem = allocate_memory, .create_ctx = create_context };
struct nvkmd_dev *aluminos_nvk_memory_device(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   if (!info || !info->sm || info->sm > UINT8_MAX || !info->tpc_count || info->tpc_count > UINT16_MAX ||
       !info->mp_per_tpc || info->mp_per_tpc > UINT8_MAX || !info->max_warps_per_mp || info->max_warps_per_mp > UINT8_MAX ||
       !info->gpc_count || info->gpc_count > UINT8_MAX || !memchr(info->name, 0, sizeof(info->name))) return NULL;
   const struct aluminos_nvk_identity *id = &info->identity;
   if (!id->chipset || id->chipset >= 0x1ff || !id->device_id || id->device_id >= UINT16_MAX ||
       id->revision > UINT8_MAX || id->domain > UINT16_MAX || id->bus > UINT8_MAX || id->device > 31 || id->function > 7)
      return NULL;
   for (unsigned i = 0; i < 6; i++)
      if (id->classes[i] > UINT16_MAX) return NULL;
   if (!owner || !ops || !ops->allocate || !ops->free || !ops->execute) return NULL;
   struct native_device *d = calloc(1, sizeof(*d));
   if (!d) return NULL;
   d->owner = owner; d->callbacks = *ops;
   d->base.ops = &device_ops; d->base.pdev = &d->physical;
   d->base.va_start = 0x200000; d->base.va_end = UINT64_C(1) << 49;
   d->physical.bind_align_B = 4096;
   d->physical.dev_info.type = NV_DEVICE_TYPE_DIS;
   d->physical.dev_info.chipset = id->chipset;
   d->physical.dev_info.device_id = id->device_id;
   d->physical.dev_info.pci.domain = id->domain;
   d->physical.dev_info.pci.bus = id->bus;
   d->physical.dev_info.pci.dev = id->device;
   d->physical.dev_info.pci.func = id->function;
   d->physical.dev_info.pci.revision_id = id->revision;
   snprintf(d->physical.dev_info.chipset_name, sizeof(d->physical.dev_info.chipset_name), "NV%03X", id->chipset);
   d->physical.dev_info.cls_copy = id->classes[0];
   d->physical.dev_info.cls_eng2d = id->classes[1];
   d->physical.dev_info.cls_eng3d = id->classes[2];
   d->physical.dev_info.cls_m2mf = id->classes[3];
   d->physical.dev_info.cls_compute = id->classes[4];
   d->physical.dev_info.cls_gpfifo = id->classes[5];
   d->physical.dev_info.sm = info->sm;
   d->physical.dev_info.tpc_count = info->tpc_count;
   d->physical.dev_info.mp_per_tpc = info->mp_per_tpc;
   d->physical.dev_info.max_warps_per_mp = info->max_warps_per_mp;
   d->physical.dev_info.gpc_count = info->gpc_count;
   memcpy(d->physical.dev_info.device_name, info->name, sizeof(info->name));
   static const struct vk_sync_type *const sync_types[] = { &aluminos_nvk_sync_type, NULL };
   d->physical.sync_types = sync_types;
   list_inithead(&d->base.mems); simple_mtx_init(&d->base.mems_mutex, mtx_plain);
   return &d->base;
}

bool aluminos_nvk_memory_qualification(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   struct nvkmd_dev *dev = aluminos_nvk_memory_device(owner, ops, info);
   if (!dev) return false;
   if (dev->pdev->dev_info.sm != info->sm || dev->pdev->dev_info.tpc_count != info->tpc_count ||
       dev->pdev->dev_info.mp_per_tpc != info->mp_per_tpc || dev->pdev->dev_info.max_warps_per_mp != info->max_warps_per_mp ||
       dev->pdev->dev_info.gpc_count != info->gpc_count || memcmp(dev->pdev->dev_info.device_name, info->name, 64)) {
      dev->ops->destroy(dev); return false;
   }
   uint8_t uuid[16];
   nv_device_uuid(&dev->pdev->dev_info, uuid, sizeof(uuid), true);
   const struct aluminos_nvk_identity *id = &info->identity;
   if (dev->pdev->dev_info.type != NV_DEVICE_TYPE_DIS || uuid[0] != (id->chipset & 255) || uuid[1] != (id->chipset >> 8) ||
       uuid[2] != 0xde || uuid[3] != 0x10 || uuid[4] != (id->device_id & 255) || uuid[5] != (id->device_id >> 8) ||
       uuid[6] != (id->domain & 255) || uuid[7] != (id->domain >> 8) || uuid[8] != id->bus || uuid[9] != id->device || uuid[10] != id->function ||
       dev->pdev->dev_info.cls_eng3d != id->classes[2] || dev->pdev->dev_info.cls_compute != id->classes[4]) {
      dev->ops->destroy(dev); return false;
   }
   if (!aluminos_nvk_sync_qualification()) { dev->ops->destroy(dev); return false; }
   struct nvkmd_ctx *ctx = NULL;
   if (nvkmd_dev_create_ctx(dev, NULL, NVKMD_ENGINE_3D | NVKMD_ENGINE_COMPUTE | NVKMD_ENGINE_COPY, &ctx) != VK_SUCCESS) {
      dev->ops->destroy(dev); return false;
   }
   bool ok = true;
   struct nvkmd_mem *unmappable = NULL;
   if (nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, NVKMD_MEM_GART, &unmappable) != VK_SUCCESS) {
      nvkmd_ctx_destroy(ctx); dev->ops->destroy(dev); return false;
   }
   void *failed = NULL;
   ok &= nvkmd_mem_map(unmappable, NULL, NVKMD_MEM_MAP_RD, NULL, &failed) == VK_ERROR_MEMORY_MAP_FAILED;
   ok &= unmappable->map_cnt == 0 && unmappable->map == NULL;
   nvkmd_mem_unref(unmappable);
   struct nvkmd_mem *unsupported = NULL;
   ok &= nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, NVKMD_MEM_VRAM, &unsupported) == VK_ERROR_FEATURE_NOT_PRESENT;
   ok &= unsupported == NULL;
   struct vk_sync *done = calloc(1, aluminos_nvk_sync_type.size);
   if (!done || vk_sync_init(NULL, done, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) {
      free(done); nvkmd_ctx_destroy(ctx); dev->ops->destroy(dev); return false;
   }
   for (unsigned i = 0; i < 12 && ok; i++) {
      ok &= vk_sync_reset(NULL, done) == VK_SUCCESS;
      struct nvkmd_mem *m = NULL;
      uint64_t requested = 4093 + i * 4096;
      if (nvkmd_dev_alloc_mapped_mem(dev, NULL, requested, 65536, NVKMD_MEM_GART,
                                    NVKMD_MEM_MAP_RDWR, &m) != VK_SUCCESS) { ok = false; break; }
      void *again = NULL, *client = NULL;
      ok = m->size_B == (requested + 4095) / 4096 * 4096 && m->va->addr % 65536 == 0;
      ok &= nvkmd_mem_map(m, NULL, NVKMD_MEM_MAP_RD, NULL, &again) == VK_SUCCESS;
      ok &= again == m->map && m->map_cnt == 2;
      ok &= nvkmd_mem_map(m, NULL, NVKMD_MEM_MAP_CLIENT | NVKMD_MEM_MAP_RDWR, NULL, &client) == VK_SUCCESS;
      ok &= client == m->map;
      volatile uint32_t *words = m->map;
      for (uint64_t j = 0; j < m->size_B / 4; j++) ok &= words[j] == 0;
      words[0] = 0x80000040; /* C797 NO_OPERATION, actual GPU fetch. */
      struct nvkmd_ctx_exec execs[510];
      for (unsigned j = 0; j < 510; j++)
         execs[j] = (struct nvkmd_ctx_exec) { .addr = m->va->addr, .size_B = 4 };
      words[1] = 0x20010040; words[2] = 0; /* non-immediate NOP header/data */
      /* An early GPU store makes partial acceptance of an invalid batch
       * observable, and requires a fresh GPU write for each valid batch. */
      words[4] = 0x200406c0; /* C797 REPORT_SEMAPHORE, four words */
      words[5] = (m->va->addr + 128) >> 32;
      words[6] = (uint32_t)(m->va->addr + 128);
      words[7] = 0x12340000 + i;
      words[8] = (1u << 28) | (15u << 12) | (1u << 4);
      words[9] = 0x20012000; /* bind compute on NVK subchannel 1 */
      words[10] = info->identity.classes[4];
      words[11] = 0x20052056; /* C7C0 SEMAPHORE_A..D + EXECUTE */
      words[12] = 0x56780000 + i; words[13] = 0;
      words[14] = (uint32_t)(m->va->addr + 132); words[15] = (m->va->addr + 132) >> 32;
      words[16] = 1u << 3; /* one-word release with system flush */
      /* Copy uses NVK subchannel 4, bound by the native channel before any
       * client submission. Its RM engine ID need not be zero. */
      for (unsigned j = 0; j < 16; j++) words[128 + j] = 0x9abc0000 + i * 16 + j;
      words[17] = 0x20088100; /* OFFSET_IN..LINE_COUNT */
      words[18] = (m->va->addr + 512) >> 32; words[19] = (uint32_t)(m->va->addr + 512);
      words[20] = (m->va->addr + 768) >> 32; words[21] = (uint32_t)(m->va->addr + 768);
      words[22] = 64; words[23] = 64; words[24] = 64; words[25] = 1;
      words[26] = 0x200180c0; words[27] = 0x386; /* pitched, non-pipelined SYS flush */
      execs[0].addr += 16; execs[0].size_B = 96;
      execs[508].addr += 4; execs[508].incomplete = true;
      execs[509].addr += 8; execs[509].no_prefetch = true;
      execs[200].addr = 0; /* Reject before any partial execution or leaked ref. */
      ok &= nvkmd_ctx_exec(ctx, NULL, 510, execs) == VK_ERROR_UNKNOWN;
      ok &= m->refcnt == 1 && words[32] == 0 && words[33] == 0;
      execs[200].addr = m->va->addr;
      execs[509].incomplete = true;
      ok &= nvkmd_ctx_exec(ctx, NULL, 510, execs) == VK_ERROR_UNKNOWN;
      execs[509].incomplete = false;
      ok &= words[32] == 0 && words[33] == 0 && m->refcnt == 1;
      ok &= vk_sync_wait(NULL, done, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
      ok &= nvkmd_ctx_wait(ctx, NULL, 1, NULL) == VK_ERROR_UNKNOWN;
      ok &= nvkmd_ctx_signal(ctx, NULL, 1, NULL) == VK_ERROR_UNKNOWN;
      ok &= nvkmd_ctx_wait(ctx, NULL, 0, NULL) == VK_SUCCESS;
      ok &= nvkmd_ctx_exec(ctx, NULL, (i == 0 || i == 11) ? 510 : 1, execs) == VK_SUCCESS;
      ok &= nvkmd_ctx_flush(ctx, NULL) == VK_SUCCESS;
      ok &= nvkmd_ctx_sync(ctx, NULL) == VK_SUCCESS;
      struct vk_sync_signal completion = { .sync = done, .stage_mask = ~(VkPipelineStageFlags2)0 };
      ok &= nvkmd_ctx_signal(ctx, NULL, 1, &completion) == VK_SUCCESS;
      ok &= vk_sync_wait(NULL, done, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS;
      struct vk_sync_wait dependency = { .sync = done, .stage_mask = ~(VkPipelineStageFlags2)0 };
      ok &= nvkmd_ctx_wait(ctx, NULL, 1, &dependency) == VK_SUCCESS;
      ok &= m->refcnt == 1;
      ok &= words[0] == 0x80000040 && words[32] == 0x12340000 + i && words[33] == 0x56780000 + i;
      for (unsigned j = 0; j < 16; j++)
         ok &= words[128 + j] == 0x9abc0000 + i * 16 + j && words[192 + j] == words[128 + j];
      for (uint64_t j = 28; j < m->size_B / 4; j++)
         if (j != 32 && j != 33 && !(j >= 128 && j < 144) && !(j >= 192 && j < 208)) ok &= words[j] == 0;
      nvkmd_mem_unmap(m, NVKMD_MEM_MAP_CLIENT);
      nvkmd_mem_unmap(m, 0); nvkmd_mem_unmap(m, 0);
      nvkmd_mem_ref(m); nvkmd_mem_unref(m);
      ok &= m->refcnt == 1;
      nvkmd_mem_unref(m);
   }
   ok &= !device(dev)->lost && list_is_empty(&dev->mems);
   vk_sync_finish(NULL, done); free(done);
   nvkmd_ctx_destroy(ctx);
   dev->ops->destroy(dev);
   return ok;
}
