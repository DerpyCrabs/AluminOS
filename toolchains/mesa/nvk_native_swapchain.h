/* SPDX-License-Identifier: MIT */
#pragma once
#include "nvk_native_wsi.h"

struct aluminos_wsi_chain;
/* Image allocation stays on the application's VkDevice. The consumer accepts
 * a GPU image, never CPU pixels. submit must enqueue the semaphore waits even
 * when the frame becomes obsolete. poll succeeds only after ALL image readers
 * have retired, independently of when a copied scanout finishes displaying.
 * poll is nonblocking. submit can apply bounded FIFO backpressure on the
 * externally synchronized presentation queue; no owner lock may span it. */
struct aluminos_wsi_chain_ops {
   void *context;
   /* Preferred backing count, still bounded by surface capabilities. A direct
    * consumer retains a scanned image independently of GPU producer work. */
   uint32_t preferred_images;
   VkResult (*create)(void *, const VkImageCreateInfo *, VkImage *, VkDeviceMemory *);
   void (*destroy)(void *, VkImage, VkDeviceMemory);
   VkResult (*submit)(void *, VkQueue, VkImage, uint32_t, const VkSemaphore *, uint64_t *);
   VkResult (*poll)(void *, uint64_t);
   VkResult (*signal_acquire)(void *, VkSemaphore, VkFence);
};
VkResult aluminos_wsi_chain_create(VkInstance, const VkSwapchainCreateInfoKHR *,
   const struct aluminos_wsi_chain_ops *, const VkAllocationCallbacks *, struct aluminos_wsi_chain **);
VkResult aluminos_wsi_chain_images(struct aluminos_wsi_chain *, uint32_t *, VkImage *);
/* Nonblocking operations, serialized by the WSI dispatch adapter. Timeout and
 * scheduler waits belong outside this core; NOT_READY never consumes an image. */
VkResult aluminos_wsi_chain_acquire(struct aluminos_wsi_chain *, VkSemaphore, VkFence, uint32_t *);
VkResult aluminos_wsi_chain_present(struct aluminos_wsi_chain *, VkQueue, uint32_t, uint32_t, const VkSemaphore *);
VkResult aluminos_wsi_chain_poll(struct aluminos_wsi_chain *);
/* Earliest display/GPU reader receipt that can make another image available. */
uint64_t aluminos_wsi_chain_wait_target(const struct aluminos_wsi_chain *);
/* Most recently submitted presentation receipt, or 0 if none yet. */
uint64_t aluminos_wsi_chain_last_receipt(const struct aluminos_wsi_chain *);
void aluminos_wsi_chain_retire(struct aluminos_wsi_chain *);
/* Caller first completes application GPU accesses, as required by Vulkan.
 * Returns NOT_READY rather than freeing memory still read by the consumer. */
VkResult aluminos_wsi_chain_destroy(struct aluminos_wsi_chain *);
/* GPU-only image backing. No persistent CPU mapping or upload buffer. */
VkResult aluminos_wsi_bind_image_memory(VkDevice,VkImage,bool,VkDeviceMemory *);
VkResult aluminos_nvk_swapchain_image_create(VkDevice, const VkImageCreateInfo *, VkImage *, VkDeviceMemory *);
void aluminos_nvk_swapchain_image_destroy(VkDevice, VkImage, VkDeviceMemory);

VkResult aluminos_nvk_swapchain_image_direct(VkDevice,VkImage,VkDeviceMemory,uint32_t,uint32_t *);

VkResult aluminos_nvk_swapchain_image_create_scanout(VkDevice,const VkImageCreateInfo *,VkImage *,VkDeviceMemory *);
