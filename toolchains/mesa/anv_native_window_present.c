/* SPDX-License-Identifier: MIT */
/* A window owns each publication until its compositor retires the sampled
 * image. Receipts belong to individual slots, even when frames are skipped. */
extern uintptr_t aluminos_desktop_chain_open(void);
extern VkResult aluminos_desktop_present_status(uintptr_t chain, uint64_t receipt);
extern VkResult aluminos_desktop_frame_publish(uint64_t window, uintptr_t chain, uint64_t receipt, bool mailbox,
                                              const struct aluminos_nvk_published_image *image, const VkRectLayerKHR *rectangles, uint32_t count);
extern void aluminos_desktop_frame_retire(uint64_t window, uintptr_t chain);
struct desktop_chain {
   uint64_t window, serial;
   uintptr_t timeline;
   bool mailbox;
   VkDevice device;
   VkQueue queue;
   VkResult (*allocate)(VkDevice,const VkImageCreateInfo *,VkImage *,VkDeviceMemory *);
   struct desktop_slot *slots;
   mtx_t mutex;
   struct u_cnd_monotonic changed;
};
struct desktop_slot {
   struct desktop_slot *next;
   struct desktop_chain *chain;
   VkImage image;
   VkFormat format;
   VkExtent3D extent;
   VkDeviceMemory memory;
   VkFence fence;
   uint64_t serial;
   bool retained;
   uint32_t fence_waiters;
};

static VkResult desktop_ready(void *owner)
{
   struct desktop_slot *s = owner;
   return vk_device_from_handle(s->chain->device)->dispatch_table.GetFenceStatus(s->chain->device,s->fence);
}
static void desktop_release(void *owner)
{
   struct desktop_slot *s = owner;
   mtx_lock(&s->chain->mutex);
   s->retained = false;
   u_cnd_monotonic_broadcast(&s->chain->changed);
   mtx_unlock(&s->chain->mutex);
}
/* Native WSI accepts only VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR. The alpha
 * bits in those images are unspecified, including when a producer clears to 0. */
bool aluminos_desktop_opaque_image(const struct aluminos_nvk_published_image *publication)
{
   return publication->poll_ready == desktop_ready && publication->release == desktop_release;
}
static VkResult nvk_window_allocate(VkDevice device, const VkImageCreateInfo *info,
                                    VkImage *image, VkDeviceMemory *memory)
{
   if (info->format == VK_FORMAT_B8G8R8A8_UNORM) {
      VkResult result = aluminos_nvk_swapchain_image_create_scanout(device,info,image,memory);
      if (result != VK_ERROR_FORMAT_NOT_SUPPORTED) return result;
   }
   return aluminos_nvk_swapchain_image_create(device,info,image,memory);
}
/* Only our retained NVK slot can lend a swapchain allocation. Other GPU
 * publications may use a different owner layout. */
VkDeviceMemory aluminos_desktop_nvk_backing(const struct aluminos_nvk_published_image *publication)
{
   if (publication->poll_ready!=desktop_ready || publication->release!=desktop_release)
      return VK_NULL_HANDLE;
   struct desktop_slot *s=publication->owner;
   if (!s || s->image!=publication->image || s->chain->allocate!=nvk_window_allocate)
      return VK_NULL_HANDLE;
   return s->memory;
}
static VkResult desktop_submit_region(void *context,VkQueue queue,VkImage image,uint64_t *receipt,const VkPresentRegionKHR *region,const VkSubmitInfo *submit)
{
   struct desktop_chain *c = context;
   struct desktop_slot *s = c->slots;
   while (s && s->image != image) s = s->next;
   if (!s || c->queue != queue || c->serial == UINT64_MAX) return VK_ERROR_INITIALIZATION_FAILED;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(c->device)->dispatch_table;
   /* Acquisition retired the old serial. Join any remaining fence observer
    * before reusing its fence, then submit without holding the chain mutex. */
   mtx_lock(&c->mutex);
   s->serial=0;
   while (s->fence_waiters) {
      if (u_cnd_monotonic_wait(&c->changed,&c->mutex)!=thrd_success) {
         mtx_unlock(&c->mutex);
         return VK_ERROR_DEVICE_LOST;
      }
   }
   mtx_unlock(&c->mutex);
   VkResult r = vk->ResetFences(c->device,1,&s->fence);
   if (r==VK_SUCCESS) r=vk->QueueSubmit(queue,1,submit,s->fence);
   if (r!=VK_SUCCESS) return r;
   struct aluminos_nvk_published_image publication = {image,s->format,s->extent.width,
      s->extent.height,s,desktop_ready,desktop_release};
   mtx_lock(&c->mutex);
   s->retained=true;
   s->serial=++c->serial;
   *receipt=s->serial;
   mtx_unlock(&c->mutex);
   r=aluminos_desktop_frame_publish(c->window,c->timeline,*receipt,c->mailbox,&publication,region ? region->pRectangles : NULL,
                                   region ? region->rectangleCount : 0);
   if (r!=VK_SUCCESS) desktop_release(s);
   return r;
}
static VkResult desktop_submit(void *context,VkQueue queue,VkImage image,uint64_t *receipt)
{
   VkSubmitInfo submit = {.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   return desktop_submit_region(context,queue,image,receipt,NULL,&submit);
}
/* Called with the chain mutex held. Submit joins fence_waiters before reset.
 * The acquire/destroy entry point owns the swapchain throughout the wait. */
static VkResult desktop_wait_fence(struct desktop_slot *slot,uint64_t timeout)
{
   struct desktop_chain *c=slot->chain;
   VkFence fence=slot->fence;
   slot->fence_waiters++;
   mtx_unlock(&c->mutex);
   VkResult result=vk_device_from_handle(c->device)->dispatch_table.WaitForFences(
      c->device,1,&fence,VK_TRUE,timeout);
   mtx_lock(&c->mutex);
   if (!--slot->fence_waiters) u_cnd_monotonic_broadcast(&c->changed);
   return result==VK_TIMEOUT ? VK_NOT_READY : result;
}
static VkResult desktop_wait(void *context,uint64_t serial,uint64_t timeout)
{
   struct desktop_chain *c=context;
   struct timespec deadline;
   uint64_t end=os_time_get_absolute_timeout(MIN2(timeout,UINT64_C(2000000000)));
   timespec_from_nsec(&deadline,end);
   mtx_lock(&c->mutex);
   if (!serial) {
      for (;;) {
         struct desktop_slot *oldest=NULL;
         bool retained=false;
         for (struct desktop_slot *slot=c->slots; slot; slot=slot->next) {
            if (!slot->serial) continue;
            if (slot->retained) {retained=true;continue;}
            VkResult ready=desktop_ready(slot);
            if (ready!=VK_NOT_READY) {mtx_unlock(&c->mutex);return ready;}
            if (!oldest || slot->serial<oldest->serial) oldest=slot;
         }
         uint64_t now=os_time_get_nano();
         if (!timeout || now>=end) {mtx_unlock(&c->mutex);return VK_NOT_READY;}
         if (oldest) {
            /* A single queue produces these receipts in order. Bound this
             * wait when a compositor release could make another slot ready. */
            uint64_t interval=retained ? MIN2(end-now,UINT64_C(100000)) : end-now;
            VkResult result=desktop_wait_fence(oldest,interval);
            if (result<0) {mtx_unlock(&c->mutex);return result;}
            continue;
         }
         int status=u_cnd_monotonic_timedwait(&c->changed,&c->mutex,&deadline);
         if (status!=thrd_success && status!=thrd_timedout) {
            mtx_unlock(&c->mutex);return VK_ERROR_DEVICE_LOST;
         }
      }
   }
   struct desktop_slot *s=c->slots;
   while (s && s->serial!=serial) s=s->next;
   VkResult r=serial && serial<=c->serial ? VK_SUCCESS : VK_ERROR_INITIALIZATION_FAILED;
   while (s && s->serial==serial && s->retained) {
      if (!timeout) {r=VK_NOT_READY;break;}
      int status=u_cnd_monotonic_timedwait(&c->changed,&c->mutex,&deadline);
      if (status!=thrd_success) {r=status==thrd_timedout?VK_NOT_READY:VK_ERROR_DEVICE_LOST;break;}
   }
   if (r==VK_SUCCESS && s && s->serial==serial) {
      if (!timeout) {
         r=desktop_ready(s);
         // The chain consumes a successful poll and may acquire this slot.
         // Exclude that completed receipt from subsequent wait-any scans.
         if (r==VK_SUCCESS) s->serial=0;
      } else {
         uint64_t now=os_time_get_nano();
         r=desktop_wait_fence(s,now<end ? end-now : 0);
      }
   }
   mtx_unlock(&c->mutex);
   return r;
}
/* The compositor owns the presentation timeline. Never consume a fence or
 * release the displayed image here. Bound sleep even without a new submission. */
static VkResult desktop_presented(void *context,uint64_t serial,uint64_t timeout)
{
   struct desktop_chain *c=context;
   VkResult result=aluminos_desktop_present_status(c->timeline,serial);
   if (result!=VK_NOT_READY || !timeout) return result;
   struct timespec deadline;
   timespec_from_nsec(&deadline,os_time_get_absolute_timeout(MIN2(timeout,UINT64_C(1000000))));
   mtx_lock(&c->mutex);
   int status=u_cnd_monotonic_timedwait(&c->changed,&c->mutex,&deadline);
   mtx_unlock(&c->mutex);
   if (status!=thrd_success && status!=thrd_timedout) return VK_ERROR_DEVICE_LOST;
   return aluminos_desktop_present_status(c->timeline,serial);
}
static VkResult desktop_poll(void *context,uint64_t serial) { return desktop_wait(context,serial,0); }

static VkResult anv_window_allocate(VkDevice device,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct anv_image *allocation;
   VkResult r=create_tiled_image(anv_device_from_handle(device),info,&allocation);
   if (r!=VK_SUCCESS) return r;
   *image=anv_image_to_handle(allocation);
   r=aluminos_wsi_bind_image_memory(device,*image,false,memory);
   if (r!=VK_SUCCESS) anv_DestroyImage(device,*image,NULL);
   return r;
}
static VkResult desktop_allocate(void *context,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct desktop_chain *c=context;
   VkResult r=c->allocate(c->device,info,image,memory);
   if (r!=VK_SUCCESS) return r;
   struct desktop_slot *s=calloc(1,sizeof(*s));
   VkFenceCreateInfo fence={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
   r=s?vk_device_from_handle(c->device)->dispatch_table.CreateFence(c->device,&fence,NULL,&s->fence):VK_ERROR_OUT_OF_HOST_MEMORY;
   if (r!=VK_SUCCESS) {
      free(s);
      aluminos_nvk_swapchain_image_destroy(c->device,*image,*memory);
      return r;
   }
   s->memory=*memory;
   s->image=*image;
   s->format=info->format;
   s->extent=info->extent;
   s->chain=c;
   s->next=c->slots;
   c->slots=s;
   return VK_SUCCESS;
}
static void desktop_free(void *context,VkImage image,VkDeviceMemory memory)
{
   struct desktop_chain *c=context;
   struct desktop_slot **p=&c->slots;
   while (*p && (*p)->image!=image) p=&(*p)->next;
   assert(*p && !(*p)->retained);
   struct desktop_slot *s=*p;
   *p=s->next;
   vk_device_from_handle(c->device)->dispatch_table.DestroyFence(c->device,s->fence,NULL);
   free(s);
   aluminos_nvk_swapchain_image_destroy(c->device,image,memory);
}
static VkResult desktop_retire(void *context)
{
   struct desktop_chain *c=context;
   aluminos_desktop_frame_retire(c->window,c->timeline);
   return VK_SUCCESS;
}
static VkResult desktop_disconnect(void *context)
{
   struct desktop_chain *c=context;
   if (c->slots) return VK_ERROR_DEVICE_LOST;
   u_cnd_monotonic_destroy(&c->changed);
   mtx_destroy(&c->mutex);
   free(c);
   return VK_SUCCESS;
}
VkResult aluminos_desktop_window_presenter(bool intel,uint64_t window,VkDevice device,const VkSwapchainCreateInfoKHR *info,struct aluminos_wsi_consumer *out)
{
   struct desktop_chain *c=calloc(1,sizeof(*c));
   if (!c) return VK_ERROR_OUT_OF_HOST_MEMORY;
   if (mtx_init(&c->mutex,mtx_plain)!=thrd_success) {free(c);return VK_ERROR_OUT_OF_HOST_MEMORY;}
   if (u_cnd_monotonic_init(&c->changed)!=thrd_success) {
      mtx_destroy(&c->mutex);free(c);return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   c->allocate=intel ? anv_window_allocate : nvk_window_allocate;
   c->device=device;
   c->window=window;
   c->timeline=aluminos_desktop_chain_open();
   c->mailbox=info->presentMode==VK_PRESENT_MODE_MAILBOX_KHR || info->presentMode==VK_PRESENT_MODE_IMMEDIATE_KHR;
   vk_device_from_handle(device)->dispatch_table.GetDeviceQueue(device,0,0,&c->queue);
   *out=(struct aluminos_wsi_consumer){.context=c,.submit=desktop_submit,.submit_region=desktop_submit_region,.poll=desktop_poll,
      .disconnect=desktop_disconnect,.create_image=desktop_allocate,.destroy_image=desktop_free,
      .prepare_destroy=desktop_retire,.wait_retired=desktop_wait,.wait_presented=desktop_presented};
   return VK_SUCCESS;
}
