/* SPDX-License-Identifier: MIT */
#include "nvk_native_memory.h"
#include "nvkmd/nvkmd.h"
#include <stdlib.h>

struct native_device {
   struct nvkmd_dev base;
   struct nvkmd_pdev physical;
   void *owner;
   struct aluminos_nvk_memory_ops callbacks;
   bool lost;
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
static void destroy_device(struct nvkmd_dev *dev)
{
   assert(list_is_empty(&dev->mems));
   simple_mtx_destroy(&dev->mems_mutex); free(device(dev));
}
static const struct nvkmd_dev_ops device_ops = { .destroy = destroy_device, .alloc_mem = allocate_memory };
struct nvkmd_dev *aluminos_nvk_memory_device(void *owner, const struct aluminos_nvk_memory_ops *ops)
{
   if (!owner || !ops || !ops->allocate || !ops->free || !ops->submit) return NULL;
   struct native_device *d = calloc(1, sizeof(*d));
   if (!d) return NULL;
   d->owner = owner; d->callbacks = *ops;
   d->base.ops = &device_ops; d->base.pdev = &d->physical;
   d->base.va_start = 0x200000; d->base.va_end = UINT64_C(1) << 49;
   d->physical.bind_align_B = 4096;
   list_inithead(&d->base.mems); simple_mtx_init(&d->base.mems_mutex, mtx_plain);
   return &d->base;
}

bool aluminos_nvk_memory_qualification(void *owner, const struct aluminos_nvk_memory_ops *ops)
{
   struct nvkmd_dev *dev = aluminos_nvk_memory_device(owner, ops);
   if (!dev) return false;
   bool ok = true;
   struct nvkmd_mem *unmappable = NULL;
   if (nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, NVKMD_MEM_GART, &unmappable) != VK_SUCCESS) {
      dev->ops->destroy(dev); return false;
   }
   void *failed = NULL;
   ok &= nvkmd_mem_map(unmappable, NULL, NVKMD_MEM_MAP_RD, NULL, &failed) == VK_ERROR_MEMORY_MAP_FAILED;
   ok &= unmappable->map_cnt == 0 && unmappable->map == NULL;
   nvkmd_mem_unref(unmappable);
   struct nvkmd_mem *unsupported = NULL;
   ok &= nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, NVKMD_MEM_VRAM, &unsupported) == VK_ERROR_FEATURE_NOT_PRESENT;
   ok &= unsupported == NULL;
   for (unsigned i = 0; i < 12 && ok; i++) {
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
      uint32_t *words = m->map;
      for (uint64_t j = 0; j < m->size_B / 4; j++) ok &= words[j] == 0;
      words[0] = 0x80000040; /* C797 NO_OPERATION, actual GPU fetch. */
      ok &= ops->submit(owner, memory(m)->allocation.id, 0, 4) == VK_SUCCESS;
      ok &= words[0] == 0x80000040;
      nvkmd_mem_unmap(m, NVKMD_MEM_MAP_CLIENT);
      nvkmd_mem_unmap(m, 0); nvkmd_mem_unmap(m, 0);
      nvkmd_mem_ref(m); nvkmd_mem_unref(m);
      ok &= m->refcnt == 1;
      nvkmd_mem_unref(m);
   }
   ok &= !device(dev)->lost && list_is_empty(&dev->mems);
   dev->ops->destroy(dev);
   return ok;
}
