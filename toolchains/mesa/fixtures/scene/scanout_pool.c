/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef int VkResult;
typedef int VkDevice;
typedef int VkPresentModeKHR;
#define VK_SUCCESS 0
#define VK_NOT_READY 1
#define VK_ERROR_OUT_OF_HOST_MEMORY -1
#define VK_ERROR_INITIALIZATION_FAILED -2
#define VK_ERROR_UNKNOWN -13
struct nvkmd_dev { int unused; };
struct nvk_device { struct nvkmd_dev *nvkmd; };
static struct nvkmd_dev backend;
static struct nvk_device device_object = {&backend};
static struct nvk_device *nvk_device_from_handle(VkDevice device)
{ assert(device == 1); return &device_object; }
struct aluminos_nvk_scanout { unsigned imported; };
struct aluminos_nvk_scanout_pool {
   uint64_t token, lease;
   uint32_t count, slot;
   bool pending, writing;
   struct aluminos_nvk_scanout *slots;
};
void aluminos_nvk_present_pool_destroy(VkDevice, struct aluminos_nvk_scanout_pool *);
static unsigned opens, imports, releases, closes, acquires, begins, polls, cancels;
static unsigned fail_import_slot = UINT32_MAX;
static VkResult begin_result = VK_SUCCESS, poll_result = VK_SUCCESS;
static uint64_t next_lease = 41;
static uint32_t next_slot;
static VkResult aluminos_nvk_pool_open(struct nvkmd_dev *dev, uint32_t output,
                                      uint64_t *token, uint32_t *count)
{ assert(dev == &backend && output == 3); opens++; *token = 9; *count = 3; return VK_SUCCESS; }
static VkResult import_output_slot(VkDevice device, uint32_t output, uint64_t token,
                                   uint32_t slot, struct aluminos_nvk_scanout *out)
{ assert(device == 1 && output == 3 && token == 9 && slot < 3);
  imports++; if (slot == fail_import_slot) return VK_ERROR_INITIALIZATION_FAILED;
  out->imported = 1; return VK_SUCCESS; }
static void aluminos_nvk_present_release(VkDevice device, struct aluminos_nvk_scanout *out)
{ assert(device == 1); if (out->imported) releases++; out->imported = 0; }
static VkResult aluminos_nvk_pool_close(struct nvkmd_dev *dev, uint64_t token)
{ assert(dev == &backend && token == 9); closes++; return VK_SUCCESS; }
static VkResult aluminos_nvk_pool_acquire(struct nvkmd_dev *dev, uint64_t token,
                                         uint64_t *lease, uint32_t *slot)
{ assert(dev == &backend && token == 9); acquires++; *lease = next_lease; *slot = next_slot; return VK_SUCCESS; }
static VkResult aluminos_nvk_pool_cancel(struct nvkmd_dev *dev, uint64_t lease)
{ assert(dev == &backend && lease == next_lease); cancels++; return VK_SUCCESS; }
static VkResult aluminos_nvk_pool_begin(struct nvkmd_dev *dev, uint64_t lease,
                                       VkPresentModeKHR mode)
{ assert(dev == &backend && lease == next_lease && mode == 2); begins++; return begin_result; }
static VkResult aluminos_nvk_pool_poll(struct nvkmd_dev *dev, uint64_t lease, uint64_t *stamp)
{ assert(dev == &backend && lease == next_lease); polls++; if (poll_result == VK_SUCCESS) *stamp = 77; return poll_result; }

/* PRODUCTION */

int main(void)
{
   struct aluminos_nvk_scanout_pool pool;
   assert(aluminos_nvk_present_pool_open(1, 3, &pool) == VK_SUCCESS);
   assert(opens == 1 && imports == 3 && pool.count == 3);
   for (unsigned i = 0; i < 32; i++) {
      next_lease = 41 + i; next_slot = i % 3;
      assert(aluminos_nvk_present_pool_acquire(1, &pool) == VK_SUCCESS);
      assert(pool.lease == next_lease && pool.slot == next_slot);
      assert(aluminos_nvk_present_pool_acquire(1, &pool) == VK_ERROR_UNKNOWN);
      assert(aluminos_nvk_present_pool_begin(1, &pool, 2) == VK_SUCCESS);
      assert(pool.pending && !pool.writing);
      poll_result = VK_NOT_READY;
      uint64_t stamp = 0;
      assert(aluminos_nvk_present_pool_poll(1, &pool, &stamp) == VK_NOT_READY);
      assert(pool.lease == next_lease && pool.pending);
      poll_result = VK_SUCCESS;
      assert(aluminos_nvk_present_pool_poll(1, &pool, &stamp) == VK_SUCCESS);
      assert(stamp == 77 && !pool.lease && !pool.pending);
   }
   assert(opens == 1 && imports == 3 && acquires == 32 && begins == 32 && polls == 64);
   aluminos_nvk_present_pool_destroy(1, &pool);
   assert(releases == 3 && closes == 1 && cancels == 0 && !pool.token && !pool.slots);

   fail_import_slot = 1;
   assert(aluminos_nvk_present_pool_open(1, 3, &pool) == VK_ERROR_INITIALIZATION_FAILED);
   assert(imports == 5 && releases == 4 && closes == 2 && !pool.token && !pool.slots);
   fail_import_slot = UINT32_MAX;

   assert(aluminos_nvk_present_pool_open(1, 3, &pool) == VK_SUCCESS);
   next_lease = 90; next_slot = 1;
   assert(aluminos_nvk_present_pool_acquire(1, &pool) == VK_SUCCESS);
   aluminos_nvk_present_pool_destroy(1, &pool);
   assert(cancels == 1 && closes == 3);

   assert(aluminos_nvk_present_pool_open(1, 3, &pool) == VK_SUCCESS);
   assert(aluminos_nvk_present_pool_acquire(1, &pool) == VK_SUCCESS);
   pool.writing = true;
   aluminos_nvk_present_pool_destroy(1, &pool);
   assert(cancels == 1 && closes == 4);

   assert(aluminos_nvk_present_pool_open(1, 3, &pool) == VK_SUCCESS);
   assert(aluminos_nvk_present_pool_acquire(1, &pool) == VK_SUCCESS);
   begin_result = VK_ERROR_UNKNOWN;
   assert(aluminos_nvk_present_pool_begin(1, &pool, 2) == VK_ERROR_UNKNOWN);
   assert(pool.pending && !pool.writing);
   aluminos_nvk_present_pool_destroy(1, &pool);
   assert(cancels == 1 && closes == 5);
   return 0;
}
