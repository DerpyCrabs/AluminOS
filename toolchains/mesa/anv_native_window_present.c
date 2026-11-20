/* SPDX-License-Identifier: MIT */
/* A window owns each publication until its compositor retires the sampled
 * image. Receipts belong to individual slots, even when frames are skipped. */
extern VkResult aluminos_desktop_frame_publish(uint64_t window, const void *chain, bool mailbox,
                                              const struct aluminos_nvk_published_image *image);
extern void aluminos_desktop_frame_retire(uint64_t window, const void *chain);
struct desktop_chain {
   uint64_t window, serial;
   bool mailbox;
   VkDevice device;
   VkQueue queue;
   struct desktop_slot *slots;
   mtx_t mutex;
   struct u_cnd_monotonic changed;
};
struct desktop_slot {
   struct desktop_slot *next;
   struct desktop_chain *chain;
   VkImage image;
   VkFence fence;
   uint64_t serial;
   bool retained;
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
static VkResult desktop_submit(void *context,VkQueue queue,VkImage image,uint64_t *receipt)
{
   struct desktop_chain *c = context;
   struct desktop_slot *s = c->slots;
   while (s && s->image != image) s = s->next;
   if (!s || c->queue != queue || c->serial == UINT64_MAX) return VK_ERROR_INITIALIZATION_FAILED;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(c->device)->dispatch_table;
   VkResult r = vk->ResetFences(c->device,1,&s->fence);
   VkSubmitInfo submit = {.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   if (r==VK_SUCCESS) r=vk->QueueSubmit(queue,1,&submit,s->fence);
   if (r!=VK_SUCCESS) return r;
   const struct vk_image *im=&anv_image_from_handle(image)->vk;
   struct aluminos_nvk_published_image publication = {image,im->format,im->extent.width,
      im->extent.height,s,desktop_ready,desktop_release};
   mtx_lock(&c->mutex);
   s->retained=true;
   s->serial=++c->serial;
   *receipt=s->serial;
   mtx_unlock(&c->mutex);
   r=aluminos_desktop_frame_publish(c->window,c,c->mailbox,&publication);
   if (r!=VK_SUCCESS) desktop_release(s);
   return r;
}
static VkResult desktop_wait(void *context,uint64_t serial,uint64_t timeout)
{
   struct desktop_chain *c=context;
   struct timespec deadline;
   timespec_from_nsec(&deadline,os_time_get_absolute_timeout(MIN2(timeout,UINT64_C(2000000000))));
   mtx_lock(&c->mutex);
   struct desktop_slot *s=c->slots;
   while (s && s->serial!=serial) s=s->next;
   VkResult r=serial && serial<=c->serial ? VK_SUCCESS : VK_ERROR_INITIALIZATION_FAILED;
   while (s && s->retained) {
      if (!timeout) {r=VK_NOT_READY;break;}
      int status=u_cnd_monotonic_timedwait(&c->changed,&c->mutex,&deadline);
      if (status!=thrd_success) {r=status==thrd_timedout?VK_NOT_READY:VK_ERROR_DEVICE_LOST;break;}
   }
   if (r==VK_SUCCESS && s) r=desktop_ready(s);
   mtx_unlock(&c->mutex);
   return r;
}
static VkResult desktop_poll(void *context,uint64_t serial) { return desktop_wait(context,serial,0); }

static VkResult desktop_allocate(void *context,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct desktop_chain *c=context;
   struct anv_image *allocation;
   struct anv_device *device=anv_device_from_handle(c->device);
   VkResult r=create_tiled_image(device,info,&allocation);
   if (r!=VK_SUCCESS) return r;
   *image=anv_image_to_handle(allocation);
   r=aluminos_wsi_bind_image_memory(c->device,*image,false,memory);
   if (r!=VK_SUCCESS) {anv_DestroyImage(c->device,*image,NULL);return r;}
   struct desktop_slot *s=calloc(1,sizeof(*s));
   VkFenceCreateInfo fence={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
   r=s?device->vk.dispatch_table.CreateFence(c->device,&fence,NULL,&s->fence):VK_ERROR_OUT_OF_HOST_MEMORY;
   if (r!=VK_SUCCESS) {
      free(s);
      aluminos_nvk_swapchain_image_destroy(c->device,*image,*memory);
      return r;
   }
   s->image=*image;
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
   aluminos_desktop_frame_retire(c->window,c);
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
VkResult aluminos_anv_window_presenter(uint64_t window,VkDevice device,const VkSwapchainCreateInfoKHR *info,struct aluminos_wsi_consumer *out)
{
   struct desktop_chain *c=calloc(1,sizeof(*c));
   if (!c) return VK_ERROR_OUT_OF_HOST_MEMORY;
   if (mtx_init(&c->mutex,mtx_plain)!=thrd_success) {free(c);return VK_ERROR_OUT_OF_HOST_MEMORY;}
   if (u_cnd_monotonic_init(&c->changed)!=thrd_success) {
      mtx_destroy(&c->mutex);free(c);return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   c->device=device;
   c->window=window;
   c->mailbox=info->presentMode==VK_PRESENT_MODE_MAILBOX_KHR;
   vk_device_from_handle(device)->dispatch_table.GetDeviceQueue(device,0,0,&c->queue);
   *out=(struct aluminos_wsi_consumer){.context=c,.submit=desktop_submit,.poll=desktop_poll,
      .disconnect=desktop_disconnect,.create_image=desktop_allocate,.destroy_image=desktop_free,
      .prepare_destroy=desktop_retire,.wait_retired=desktop_wait};
   return VK_SUCCESS;
}
