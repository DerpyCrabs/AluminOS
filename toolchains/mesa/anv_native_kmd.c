/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native_memory.h"
#include "anv_native.h"
#include <stdatomic.h>
#include <stdio.h>
#include <sys/mman.h>

#include "anv_native_queue.h"

static _Atomic uint64_t wc_fallback_to_pat3;

static struct aluminos_anv_owner *owner(struct anv_device *device)
{
   if (!device || !device->info || device->info->kmd_type != INTEL_KMD_TYPE_ALUMINOS ||
       !device->physical || !device->physical->instance)
      return NULL;
   return device->physical->instance->native_owner;
}
static VkResult result(struct anv_device *device, enum anv_native_status status)
{
   switch (status) {
   case ANV_NATIVE_OK: return VK_SUCCESS;
   case ANV_NATIVE_NOMEM:
   case ANV_NATIVE_BUSY: return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   case ANV_NATIVE_INVALID: return VK_ERROR_UNKNOWN;
   case ANV_NATIVE_LOST:
   default: return vk_device_set_lost(&device->vk, "native Intel memory ownership lost");
   }
}
static uint32_t create(struct anv_device *device,
                       const struct intel_memory_class_instance **regions,
                       uint16_t count, uint64_t bytes, enum anv_bo_alloc_flags flags,
                       uint64_t *actual)
{
   const uint32_t supported = ANV_BO_ALLOC_32BIT_ADDRESS | ANV_BO_ALLOC_MAPPED |
      ANV_BO_ALLOC_HOST_COHERENT | ANV_BO_ALLOC_CAPTURE | ANV_BO_ALLOC_FIXED_ADDRESS |
      ANV_BO_ALLOC_CLIENT_VISIBLE_ADDRESS | ANV_BO_ALLOC_AUX_TT_ALIGNED |
      ANV_BO_ALLOC_AUX_CCS | ANV_BO_ALLOC_SCANOUT |
      ANV_BO_ALLOC_NO_LOCAL_MEM | ANV_BO_ALLOC_DESCRIPTOR_POOL | ANV_BO_ALLOC_HOST_CACHED |
      ANV_BO_ALLOC_DYNAMIC_VISIBLE_POOL | ANV_BO_ALLOC_INTERNAL | ANV_BO_ALLOC_SLAB_PARENT |
      ANV_BO_ALLOC_NULL_INITIALIZED_HEAP;
   if (!actual || ((uint32_t)flags & ~supported) || count != 1 || !regions ||
       !regions[0] || regions[0]->klass != 0 || regions[0]->instance != 0)
      return 0;
   uint32_t handle = 0;
   /* Pure DEVICE_LOCAL allocations (including dynamic_visible type 3) are never
    * CPU-mapped and stay on PAT[0] instead of consuming the finite WC pool.
    * Direct display scanout surfaces use PAT[2] (L3/L4 UC) so Xe2/Xe3 display
    * engines observe GPU writes directly from DRAM without stale L4 cache. */
   const uint32_t host_wc = ANV_BO_ALLOC_HOST_COHERENT | ANV_BO_ALLOC_MAPPED;
   uint8_t pat = (flags & ANV_BO_ALLOC_SCANOUT) ? 2 :
                 (flags & ANV_BO_ALLOC_HOST_CACHED) ? 3 : ((flags & host_wc) ? 1 : 0);
   enum anv_native_status status = aluminos_anv_memory_allocate(owner(device), bytes, pat, &handle, actual);
   if (pat == 1 && status == ANV_NATIVE_NOMEM) {
      status = aluminos_anv_memory_allocate(owner(device), bytes, 3, &handle, actual);
      if (status == ANV_NATIVE_OK) {
         uint64_t count = atomic_fetch_add_explicit(&wc_fallback_to_pat3, 1, memory_order_relaxed) + 1;
         if ((count & (count - 1)) == 0) {
            fprintf(stderr, "AluminOS: ANV wc_fallback_to_pat3=%llu bytes=%llu\n",
                    (unsigned long long)count, (unsigned long long)bytes);
         }
      }
   }
   if (status == ANV_NATIVE_LOST) result(device, status);
   return status == ANV_NATIVE_OK ? handle : 0;
}
static uint32_t userptr(struct anv_device *device, void *pointer, uint64_t bytes)
{
   (void)device; (void)pointer; (void)bytes;
   return 0; /* Host-pointer import is not admitted. */
}
static void close_bo(struct anv_device *device, struct anv_bo *bo)
{
   enum anv_native_status status = aluminos_anv_memory_release(owner(device), bo->gem_handle);
   if (status != ANV_NATIVE_OK) {
      aluminos_anv_owner_mark_lost(owner(device));
      vk_device_set_lost(&device->vk, "native Intel allocation retained after failed close");
   }
}
static void *map(struct anv_device *device, struct anv_bo *bo,
                 uint64_t offset, uint64_t size, void *placed)
{
   if (placed) return MAP_FAILED;
   void *pointer = NULL;
   enum anv_native_status status = aluminos_anv_memory_map(owner(device), bo->gem_handle, offset, size, &pointer);
   if (status == ANV_NATIVE_LOST) result(device, status);
   return status == ANV_NATIVE_OK ? pointer : MAP_FAILED;
}
static VkResult bind_bo(struct anv_device *device, struct anv_bo *bo)
{
   return result(device, aluminos_anv_memory_bind(owner(device), bo->gem_handle, bo->offset));
}
static VkResult unbind_bo(struct anv_device *device, struct anv_bo *bo)
{
   return result(device, aluminos_anv_memory_unbind(owner(device), bo->gem_handle));
}
static VkResult sparse(struct anv_device *device, struct anv_sparse_submission *submit,
                        enum anv_vm_bind_flags flags)
{
   /* Device creation's null-initialized prefetch heap is synchronous. Public
    * sparse submissions and external synchronization remain unadvertised. */
   if (!owner(device) || !submit || submit->queue || !submit->binds ||
       submit->binds_len != 1 || submit->binds_capacity < 1 ||
       submit->wait_count || submit->signal_count ||
       flags != ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   const struct anv_vm_bind *bind = submit->binds;
   if (bind->bo || bind->bo_offset ||
       bind->address != device->physical->va.null_initialized_heap.addr ||
       bind->size != device->physical->va.null_initialized_heap.size ||
       (bind->op != ANV_VM_BIND && bind->op != ANV_VM_UNBIND))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   return result(device, aluminos_anv_memory_zero_range(owner(device),
                 bind->address, bind->size, bind->op == ANV_VM_BIND));
}
static uint32_t flags(struct anv_device *device, enum anv_bo_alloc_flags allocation_flags)
{
   (void)device; (void)allocation_flags;
   return 0; /* No Linux execution-object flags in the native queue. */
}
const struct anv_kmd_backend *anv_kmd_backend_get(enum intel_kmd_type type)
{
   static const struct anv_kmd_backend backend = {
      .gem_create = create, .gem_create_userptr = userptr,
      .gem_close = close_bo, .gem_mmap = map,
      .vm_bind = sparse, .vm_bind_bo = bind_bo, .vm_unbind_bo = unbind_bo,
      .queue_exec_locked = aluminos_anv_queue_exec_locked,
      .queue_exec_async = aluminos_anv_queue_exec_async, .bo_alloc_flags_to_bo_flags = flags,
   };
   return type == INTEL_KMD_TYPE_ALUMINOS ? &backend : NULL;
}

VkResult aluminos_anv_unmap_bo(struct anv_device *device, struct anv_bo *bo,
                               void *pointer, size_t size, bool replace)
{
   if (replace) return VK_ERROR_MEMORY_MAP_FAILED;
   struct anv_bo *real = anv_bo_get_real(bo);
   void *base = NULL;
   enum anv_native_status status = aluminos_anv_memory_map(owner(device), real->gem_handle,
                                                           0, real->actual_size, &base);
   if (status != ANV_NATIVE_OK) return result(device, status);
   uintptr_t start = (uintptr_t)base, map = (uintptr_t)pointer;
   if (!size || map < start || map - start > real->actual_size ||
       size > real->actual_size - (map - start))
      return VK_ERROR_MEMORY_MAP_FAILED;
   /* The owning allocation retains this WB mapping until release. Vulkan
    * unmap ends the application's borrow; it cannot free the GPU's backing. */
   return VK_SUCCESS;
}
