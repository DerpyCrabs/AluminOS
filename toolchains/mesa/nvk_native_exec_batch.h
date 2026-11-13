/* SPDX-License-Identifier: MIT */
#ifndef NVK_NATIVE_EXEC_BATCH_H
#define NVK_NATIVE_EXEC_BATCH_H
/* Include after nvkmd.h. CPU metadata only; ctx_exec retains GPU backing. */
#define NVK_NATIVE_EXEC_LIMIT 510
struct nvk_native_exec_batch {
   struct nvkmd_ctx_exec items[NVK_NATIVE_EXEC_LIMIT];
   uint32_t count;
};
typedef VkResult (*nvk_native_exec_emit)(void *, uint32_t,
                                      const struct nvkmd_ctx_exec *);
static inline VkResult
nvk_native_exec_batch_flush(struct nvk_native_exec_batch *batch,
                           nvk_native_exec_emit emit, void *data)
{
   if (!batch->count) return VK_SUCCESS;
   if (batch->items[batch->count - 1].incomplete) return VK_ERROR_UNKNOWN;
   VkResult result = emit(data, batch->count, batch->items);
   if (result == VK_SUCCESS) batch->count = 0;
   return result;
}
static inline VkResult
nvk_native_exec_batch_add(struct nvk_native_exec_batch *batch,
                         struct nvkmd_ctx_exec item,
                         nvk_native_exec_emit emit, void *data)
{
   if (batch->count == NVK_NATIVE_EXEC_LIMIT) {
      /* Keep an incomplete method and its continuation in one publication. */
      uint32_t prefix = batch->count;
      while (prefix && batch->items[prefix - 1].incomplete) prefix--;
      if (!prefix) return VK_ERROR_UNKNOWN;
      VkResult result = emit(data, prefix, batch->items);
      if (result != VK_SUCCESS) return result;
      batch->count -= prefix;
      for (uint32_t i = 0; i < batch->count; i++)
         batch->items[i] = batch->items[prefix + i];
   }
   batch->items[batch->count++] = item;
   return VK_SUCCESS;
}
#endif
