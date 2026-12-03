/* SPDX-License-Identifier: MIT */
#include "nvk_native_scene.h"
#include "nvk_native_swapchain.h"
#include "nvk_native_sync.h"
#include "skia_native_context.h"
#include "nvk_native_timestamps.h"
#include "nvk_native_composite.h"
#include "nvk_device.h"
#include "nvk_image.h"
#include "nvk_device_memory.h"
#include "nvkmd/nvkmd.h"
#include "nvk_physical_device.h"
#include "vk_queue.h"
#include "vk_instance.h"
#include "nvk_entrypoints.h"
#include "util/os_time.h"
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

struct scene_output {
   struct aluminos_nvk_target target;
   struct aluminos_nvk_scanout_pool scanouts;
   bool pending, timing_valid, direct_flip, redraw_after_direct;
   uint32_t current_context, next_context;
   struct aluminos_nvk_surface *current_surface, *next_surface;
   uint64_t gpu_render_ns, gpu_copy_ns;
};
struct aluminos_nvk_surface {
   struct aluminos_nvk_surface *next;
   struct aluminos_nvk_texture texture;
   struct aluminos_nvk_texture_rect *damage;
   VkDescriptorSet set;
   VkDeviceMemory alias_memory;
   void *external_owner;
   void (*external_release)(void *);
   bool present_image, direct_only, transitioned;
   uint32_t direct_output;
   bool uploaded; /* once per recording: staging cannot be overwritten twice */
};
struct aluminos_nvk_scene {
   struct aluminos_nvk_owner *owner;
   VkInstance instance;
   VkDevice device;
   VkQueue queue;
   VkQueue video_queue;
   uint32_t video_queue_family;
   VkPhysicalDeviceMemoryProperties heaps;
   struct aluminos_nvk_compositor compositor;
   struct aluminos_nvk_surface *surfaces;
   struct scene_output *outputs;
   uint32_t output_count, current_output, completed_output;
   VkPresentModeKHR present_mode;
   VkCommandPool pool;
   VkCommandBuffer cmd;
   VkFence fence;
   VkQueryPool timestamps;
   uint32_t timestamp_bits;
   float timestamp_period;
   uint64_t gpu_render_ns, gpu_copy_ns;
   bool timing_valid;
   struct aluminos_nvk_draw *draws;
   uint32_t draw_capacity;
   bool recording, pending, rendering, failed, borrowed_device;
};
static struct aluminos_nvk_scanout *output_scanout(struct aluminos_nvk_scene *s,uint32_t index)
{
   struct aluminos_nvk_scanout_pool *pool=&s->outputs[index].scanouts;
   return pool->slots ? &pool->slots[pool->slot] : NULL;
}
static struct aluminos_nvk_target *target(struct aluminos_nvk_scene *s)
{
   return s->current_output ? &s->outputs[s->current_output].target : &s->compositor.target;
}
#define VK(s) (&nvk_device_from_handle((s)->device)->vk.dispatch_table)

static VkResult restore_composition(struct aluminos_nvk_scene *,uint32_t);
VkResult aluminos_nvk_scene_yield_output(struct aluminos_nvk_scene *s,uint32_t index)
{
   if (index>=s->output_count || s->failed) return VK_ERROR_DEVICE_LOST;
   if (s->recording || s->outputs[index].pending) return VK_NOT_READY;
   VkResult status=aluminos_nvk_scene_render_ready(s);
   if (status!=VK_SUCCESS) return status;
   status=restore_composition(s,index);
   if (status!=VK_SUCCESS) return status;
   aluminos_nvk_present_pool_destroy(s->device,&s->outputs[index].scanouts);
   return VK_SUCCESS;
}
VkResult aluminos_nvk_scene_restore_queue(struct aluminos_nvk_scene *s)
{
   return aluminos_nvk_restore_queue(s->queue);
}
void *aluminos_nvk_scene_owner(struct aluminos_nvk_scene *scene) { return scene->owner; }

VkResult aluminos_nvk_scene_budget(struct aluminos_nvk_scene *s, uint64_t *total, uint64_t *available)
{
   if (!s->owner) return VK_ERROR_FEATURE_NOT_PRESENT;
   return aluminos_nvk_owner_callbacks()->sysmem_budget(s->owner, total, available);
}

VkResult aluminos_nvk_scene_memory_usage(struct aluminos_nvk_scene *s, uint64_t *sysmem, uint64_t *vram)
{
   if (!s->owner) return VK_ERROR_FEATURE_NOT_PRESENT;
   uint64_t total, available;
   VkResult result = aluminos_nvk_owner_callbacks()->sysmem_budget(s->owner, &total, &available);
   if (result != VK_SUCCESS) return result;
   if (available > total) return VK_ERROR_UNKNOWN;
   *sysmem = total - available;
   result = aluminos_nvk_owner_callbacks()->memory_budget(s->owner, &total, &available);
   if (result != VK_SUCCESS) return result;
   if (available > total) return VK_ERROR_UNKNOWN;
   *vram = total - available;
   return VK_SUCCESS;
}

/* Exclusive scene owner; never retain a queue or browser lock while parked.
 * A notification only prompts another authoritative GPU/flip observation. */
static VkResult wait_scene(struct aluminos_nvk_scene *s,int32_t output,uint64_t *stamp)
{
   if (s->failed) return VK_ERROR_DEVICE_LOST;
   bool pending=false;
   for (uint32_t i=0;i<s->output_count;i++)
      if ((output<0 || i==(uint32_t)output) && s->outputs[i].pending) pending=true;
   if (!pending) return s->rendering?VK_ERROR_DEVICE_LOST:VK_SUCCESS;
   struct aluminos_nvk_event_handle event={0};
   VkResult result=aluminos_nvk_completion_acquire(nvk_device_from_handle(s->device)->nvkmd,&event);
   if (result!=VK_SUCCESS) {s->failed=true;return result;}
   uint64_t start=os_time_get_nano(),deadline=start+UINT64_C(2000000000);
   for (;;) {
      uint64_t epoch=event.ops->snapshot(event.owner);
      pending=false;
      for (uint32_t i=0;i<s->output_count;i++) {
         if ((output>=0 && i!=(uint32_t)output) || !s->outputs[i].pending) continue;
         uint64_t completed=0;
         result=aluminos_nvk_scene_poll_output(s,i,&completed);
         if (result==VK_SUCCESS) {if(stamp)*stamp=completed;}
         else if (result==VK_NOT_READY) pending=true;
         else goto done;
      }
      if (!pending) {result=VK_SUCCESS;break;}
      uint64_t now=os_time_get_nano();
      if (now<start || now>=deadline) {result=VK_ERROR_DEVICE_LOST;break;}
      uint64_t check=now+UINT64_C(100000000);
      event.ops->wait(event.owner,epoch,check<deadline?check:deadline);
   }
done:
   event.ops->release(event.owner);
   if (result!=VK_SUCCESS) s->failed=true;
   return result;
}
VkResult aluminos_nvk_scene_retire(struct aluminos_nvk_scene *s)
{
   return s?wait_scene(s,-1,NULL):VK_SUCCESS;
}

static void destroy_surface(struct aluminos_nvk_scene *s, struct aluminos_nvk_surface *p)
{
   if (p->external_release || p->present_image) {
      if (p->texture.view) VK(s)->DestroyImageView(s->device,p->texture.view,NULL);
      if (p->alias_memory) {
         VK(s)->DestroyImage(s->device,p->texture.image,NULL);
         VK(s)->FreeMemory(s->device,p->alias_memory,NULL);
      }
      if (p->external_release) p->external_release(p->external_owner);
   } else aluminos_nvk_texture_destroy(s->device,&p->texture);
   free(p->damage);free(p);
}

/* Keep the producer slot retained until the display notifier acknowledges its
 * replacement. Context zero selects the retained pitch surface before returning
 * the output to the composition pool. */
static VkResult restore_composition(struct aluminos_nvk_scene *s,uint32_t index)
{
   struct scene_output *out=&s->outputs[index];
   if (!out->current_context) return VK_SUCCESS;
   VkResult r=aluminos_nvk_direct_begin(nvk_device_from_handle(s->device)->nvkmd,index,0,VK_PRESENT_MODE_FIFO_KHR);
   if (r!=VK_SUCCESS) {s->failed=true;return r;}
   out->direct_flip=true;
   out->pending=true;
   return wait_scene(s,index,NULL);
}

VkResult aluminos_nvk_scene_try_direct(struct aluminos_nvk_scene *s,uint32_t index,struct aluminos_nvk_surface *surface)
{
   if (index>=s->output_count || s->failed || s->recording) return VK_ERROR_DEVICE_LOST;
   if (!surface->alias_memory || s->rendering) return VK_ERROR_FEATURE_NOT_PRESENT;
   for (uint32_t i=0;i<s->output_count;i++)
      if (s->outputs[i].pending) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct scene_output *out=&s->outputs[index];
   aluminos_nvk_present_pool_destroy(s->device,&out->scanouts);
   uint32_t context=0;
   VkResult r=aluminos_nvk_swapchain_image_direct(s->device,surface->texture.image,surface->alias_memory,index,&context);
   if (r!=VK_SUCCESS) return r;
   out->next_context=context;
   out->next_surface=surface;
   r=aluminos_nvk_direct_begin(nvk_device_from_handle(s->device)->nvkmd,index,context,VK_PRESENT_MODE_FIFO_KHR);
   if (r!=VK_SUCCESS) {s->failed=true;return r;}
   out->redraw_after_direct=true;
   out->timing_valid=false;
   out->direct_flip=true;
   out->pending=true;
   return VK_SUCCESS;
}

VkResult aluminos_nvk_scene_destroy(struct aluminos_nvk_scene *s)
{
   if (!s) return VK_SUCCESS;
   /* Unknown completion quarantines the entire scene, including imported
    * surface owners. Device reset, not a timeout, revokes hardware readers. */
   VkResult retired=aluminos_nvk_scene_retire(s);
   if (retired!=VK_SUCCESS) return retired;
   if (s->device) {
      for (uint32_t i=0;i<s->output_count;i++) {
         retired=restore_composition(s,i);
         if (retired!=VK_SUCCESS) return retired;
      }
      /* Pending execution was retired above; failed native execution quarantines
       * its backing. Unsubmitted command storage has no GPU readers. */
      if (s->pool) VK(s)->DestroyCommandPool(s->device, s->pool, NULL);
      if (s->fence) VK(s)->DestroyFence(s->device, s->fence, NULL);
      if (s->timestamps) VK(s)->DestroyQueryPool(s->device, s->timestamps, NULL);
      for (uint32_t i=0;i<s->output_count;i++) {
         aluminos_nvk_present_pool_destroy(s->device,&s->outputs[i].scanouts);
         if (i) aluminos_nvk_target_destroy(s->device,&s->outputs[i].target);
      }
      while (s->surfaces) {
         struct aluminos_nvk_surface *surface = s->surfaces;
         s->surfaces = surface->next;
         if (surface->set) aluminos_nvk_compositor_unbind(s->device, &s->compositor, surface->set);
         destroy_surface(s,surface);
      }
      aluminos_nvk_compositor_destroy(s->device, &s->compositor);
      if (!s->borrowed_device) nvk_DestroyDevice(s->device, NULL);
   }
   if (s->instance && !s->borrowed_device) nvk_DestroyInstance(s->instance, NULL);
   if (s->owner) aluminos_nvk_owner_destroy(s->owner);
   free(s->outputs); free(s->draws); free(s);
   return VK_SUCCESS;
}

/* Rendering resources belong to this scene; the Vulkan device may belong to
 * an application. This keeps swapchain composition on the producer's device,
 * without passing foreign VkImage handles into the desktop device. */
static VkResult initialize_scene_rendering(struct aluminos_nvk_scene *s)
{
   VkResult result;
#define CHECK(call) do { result=(call); if(result!=VK_SUCCESS) return result; } while(0)
   struct aluminos_nvk_scanout_info mode;
   CHECK(aluminos_nvk_present_info(s->device, &mode));
   /* Descriptor allocation limit is a resource admission policy, not a window
    * or monitor identity. Exhaustion is reported and never silently drops UI. */
   CHECK(aluminos_nvk_compositor_create(s->device, &s->heaps, mode.width, mode.height, mode.format, 4096, &s->compositor));
   uint32_t outputs=0;
   CHECK(aluminos_nvk_output_count(nvk_device_from_handle(s->device)->nvkmd,&outputs));
   if (!outputs || outputs>4) {return VK_ERROR_INITIALIZATION_FAILED;}
   s->outputs=calloc(outputs,sizeof(*s->outputs));
   if (!s->outputs) {return VK_ERROR_OUT_OF_HOST_MEMORY;}
   s->output_count=outputs;
   for (uint32_t i=1;i<outputs;i++) {
      struct aluminos_nvk_scanout_info other;
      CHECK(aluminos_nvk_present_output_info(s->device,i,&other));
      if (other.format!=mode.format) {return VK_ERROR_FORMAT_NOT_SUPPORTED;}
      CHECK(aluminos_nvk_target_create(s->device,&s->heaps,&s->compositor,other.width,other.height,&s->outputs[i].target));
   }
   VkCommandPoolCreateInfo pool = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = 0 };
   CHECK(VK(s)->CreateCommandPool(s->device, &pool, NULL, &s->pool));
   VkCommandBufferAllocateInfo commands = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = s->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
   CHECK(VK(s)->AllocateCommandBuffers(s->device, &commands, &s->cmd));
   VkFenceCreateInfo fence = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
   CHECK(VK(s)->CreateFence(s->device, &fence, NULL, &s->fence));
   if (s->timestamp_bits && s->timestamp_period > 0) {
      VkQueryPoolCreateInfo queries = { .sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO,
         .queryType = VK_QUERY_TYPE_TIMESTAMP, .queryCount = 3 };
      CHECK(VK(s)->CreateQueryPool(s->device, &queries, NULL, &s->timestamps));
   }

   CHECK(aluminos_nvk_enable_async(nvk_device_from_handle(s->device)->nvkmd));
   return VK_SUCCESS;
#undef CHECK
}

VkResult aluminos_nvk_scene_create_on_device(VkDevice device, VkQueue queue, struct aluminos_nvk_scene **out)
{
   if (!out) return VK_ERROR_INITIALIZATION_FAILED;
   *out=NULL;
   if (!device || !queue) return VK_ERROR_INITIALIZATION_FAILED;
   struct nvk_device *dev=nvk_device_from_handle(device);
   struct vk_queue *q=vk_queue_from_handle(queue);
   if (q->base.device!=&dev->vk || q->queue_family_index!=0) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct aluminos_nvk_scene *s=calloc(1,sizeof(*s));
   if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
   s->device=device; s->queue=queue; s->borrowed_device=true; s->video_queue_family=UINT32_MAX;
   VkPhysicalDevice physical=nvk_physical_device_to_handle(nvk_device_physical_mut(dev));
   s->instance=vk_instance_to_handle(nvk_device_physical_mut(dev)->vk.instance);
   PFN_vkGetPhysicalDeviceMemoryProperties memory=(void *)nvk_GetInstanceProcAddr(s->instance,"vkGetPhysicalDeviceMemoryProperties");
   PFN_vkGetPhysicalDeviceProperties properties_fn=(void *)nvk_GetInstanceProcAddr(s->instance,"vkGetPhysicalDeviceProperties");
   PFN_vkGetPhysicalDeviceQueueFamilyProperties families=(void *)nvk_GetInstanceProcAddr(s->instance,"vkGetPhysicalDeviceQueueFamilyProperties");
   VkResult result=VK_ERROR_INITIALIZATION_FAILED;
   if (!memory || !properties_fn || !families) goto fail;
   memory(physical,&s->heaps);
   VkPhysicalDeviceProperties properties;
   properties_fn(physical,&properties);
   VkQueueFamilyProperties family;
   uint32_t count=1;
   families(physical,&count,&family);
   if (!count || family.timestampValidBits>64) goto fail;
   s->timestamp_bits=family.timestampValidBits; s->timestamp_period=properties.limits.timestampPeriod;
   result=initialize_scene_rendering(s);
   if (result!=VK_SUCCESS) goto fail;
   *out=s; return VK_SUCCESS;
fail:
   aluminos_nvk_scene_destroy(s); return result;
}

VkResult aluminos_nvk_scene_create(void *borrowed, const struct aluminos_nvk_memory_ops *ops,
   const struct aluminos_nvk_render_info *info, struct aluminos_nvk_scene **out)
{
   *out = NULL;
   struct aluminos_nvk_scene *s = calloc(1, sizeof(*s));
   if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result = VK_ERROR_OUT_OF_HOST_MEMORY;
   s->owner = aluminos_nvk_owner_create(borrowed, ops);
   if (!s->owner) goto fail;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) { fprintf(stderr, "NVK scene " #call " failed: %d\n", result); goto fail; } } while (0)
   VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "AluminOS desktop", .apiVersion = VK_API_VERSION_1_3 };
   VkInstanceCreateInfo instance = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app };
   CHECK(aluminos_nvk_create_instance(s->owner, aluminos_nvk_owner_callbacks(), info, &instance, NULL, &s->instance));
   PFN_vkEnumeratePhysicalDevices enumerate = (void *)nvk_GetInstanceProcAddr(s->instance, "vkEnumeratePhysicalDevices");
   PFN_vkGetPhysicalDeviceMemoryProperties memory = (void *)nvk_GetInstanceProcAddr(s->instance, "vkGetPhysicalDeviceMemoryProperties");
   if (!enumerate || !memory) { result = VK_ERROR_INITIALIZATION_FAILED; goto fail; }
   uint32_t count = 1;
   VkPhysicalDevice physical;
   CHECK(enumerate(s->instance, &count, &physical));
   if (count != 1) { result = VK_ERROR_INITIALIZATION_FAILED; goto fail; }
   memory(physical, &s->heaps);
   PFN_vkGetPhysicalDeviceProperties properties = (void *)nvk_GetInstanceProcAddr(s->instance, "vkGetPhysicalDeviceProperties");
   PFN_vkGetPhysicalDeviceQueueFamilyProperties families = (void *)nvk_GetInstanceProcAddr(s->instance, "vkGetPhysicalDeviceQueueFamilyProperties");
   if (!properties || !families) { result = VK_ERROR_INITIALIZATION_FAILED; goto fail; }
   VkPhysicalDeviceProperties props;
   VkQueueFamilyProperties family;
   properties(physical, &props);
   count = 1; families(physical, &count, &family);
   if (!count || family.timestampValidBits > 64) { result = VK_ERROR_INITIALIZATION_FAILED; goto fail; }
   s->timestamp_bits = family.timestampValidBits;
   s->timestamp_period = props.limits.timestampPeriod;

   float priority = 1;
   VkQueueFamilyProperties2 video_families[16];
   uint32_t family_count = 16, video_family = UINT32_MAX;
   for (unsigned i=0;i<16;i++) video_families[i]=(VkQueueFamilyProperties2){.sType=VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2};
   nvk_GetPhysicalDeviceQueueFamilyProperties2(physical,&family_count,video_families);
   if (family_count>16) {result=VK_ERROR_INITIALIZATION_FAILED;goto fail;}
   for (uint32_t i=0;i<family_count;i++)
      if (video_families[i].queueFamilyProperties.queueFlags & VK_QUEUE_VIDEO_DECODE_BIT_KHR) video_family=i;
   VkDeviceQueueCreateInfo queues[2] = {
      { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = 0, .queueCount = 1, .pQueuePriorities = &priority },
      { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = video_family, .queueCount = 1, .pQueuePriorities = &priority }};
   VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES,.samplerYcbcrConversion=VK_TRUE};
   VkPhysicalDeviceTimelineSemaphoreFeatures timeline={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES,.timelineSemaphore=VK_TRUE,.pNext=&ycbcr};
   VkPhysicalDeviceSynchronization2Features sync={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES,.synchronization2=VK_TRUE,.pNext=&timeline};
   const char *video_extensions[]={VK_KHR_VIDEO_QUEUE_EXTENSION_NAME,VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME,
      VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME,VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME,VK_KHR_TIMELINE_SEMAPHORE_EXTENSION_NAME};
   VkDeviceCreateInfo device = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .pNext=video_family==UINT32_MAX?(void*)&ycbcr:(void*)&sync,
      .queueCreateInfoCount = video_family==UINT32_MAX?1:2, .pQueueCreateInfos = queues,
      .enabledExtensionCount=video_family==UINT32_MAX?0:5,.ppEnabledExtensionNames=video_extensions };
   CHECK(nvk_CreateDevice(physical, &device, NULL, &s->device));
   VK(s)->GetDeviceQueue(s->device, 0, 0, &s->queue);
   s->video_queue_family=video_family;
   if(video_family!=UINT32_MAX)VK(s)->GetDeviceQueue(s->device,video_family,0,&s->video_queue);
   CHECK(initialize_scene_rendering(s));
   *out = s;
   return VK_SUCCESS;
fail:
   aluminos_nvk_scene_destroy(s);
   return result;
#undef CHECK
}

VkResult aluminos_nvk_scene_begin(struct aluminos_nvk_scene *s)
{
   return aluminos_nvk_scene_begin_output(s,0);
}
VkResult aluminos_nvk_scene_begin_output(struct aluminos_nvk_scene *s, uint32_t index)
{
   return aluminos_nvk_scene_begin_output_mode(s,index,VK_PRESENT_MODE_FIFO_KHR);
}
VkResult aluminos_nvk_scene_begin_output_mode(struct aluminos_nvk_scene *s, uint32_t index, VkPresentModeKHR mode)
{
   if (mode!=VK_PRESENT_MODE_FIFO_KHR && mode!=VK_PRESENT_MODE_IMMEDIATE_KHR) return VK_ERROR_FEATURE_NOT_PRESENT;
   if (s->failed || s->recording || index>=s->output_count) return VK_ERROR_UNKNOWN;
   VkResult ready=aluminos_nvk_scene_render_ready(s);
   if (ready!=VK_SUCCESS) return ready;
   if (s->outputs[index].pending) return VK_NOT_READY;
   ready=restore_composition(s,index);
   if (ready!=VK_SUCCESS) return ready;
   s->current_output=index;s->present_mode=mode;
   struct aluminos_nvk_scanout_pool *pool=&s->outputs[index].scanouts;
   VkResult result=VK_SUCCESS;
   /* Import all advertised slots once. Subsequent frames only acquire display
    * write permission; no Vulkan object churn or render-VM mutation occurs. */
   if (!pool->token) result=aluminos_nvk_present_pool_open(s->device,index,pool);
   if (result==VK_SUCCESS) result=VK(s)->ResetCommandBuffer(s->cmd,0);
   if (result==VK_SUCCESS) result=aluminos_nvk_present_pool_acquire(s->device,pool);
   if (result==VK_NOT_READY) return result;
   VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
   if (result == VK_SUCCESS) result = VK(s)->BeginCommandBuffer(s->cmd, &begin);
   if (result != VK_SUCCESS) { s->failed = true; return result; }

   s->timing_valid = false;
   if (s->timestamps) {
      VK(s)->CmdResetQueryPool(s->cmd, s->timestamps, 0, 3);
      VK(s)->CmdWriteTimestamp(s->cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, s->timestamps, 0);
   }
   for (struct aluminos_nvk_surface *p = s->surfaces; p; p = p->next) p->uploaded = false;
   s->recording = true;
   return VK_SUCCESS;
}

VkResult aluminos_nvk_scene_surface(struct aluminos_nvk_scene *s, uint32_t width, uint32_t height,
   uint32_t format, struct aluminos_nvk_surface **out)
{
   if (s->failed || s->pending) return VK_ERROR_DEVICE_LOST;
   struct aluminos_nvk_surface *p = calloc(1, sizeof(*p));
   if (!p) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result = aluminos_nvk_texture_create(s->device, &s->heaps, width, height, format, &p->texture);
   if (result == VK_SUCCESS) {
      p->damage = calloc(((width + 31) / 32) * ((height + 31) / 32), sizeof(*p->damage));
      if (!p->damage) result = VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   if (result == VK_SUCCESS) result = aluminos_nvk_compositor_bind(s->device, &s->compositor, &p->texture, &p->set);
   if (result != VK_SUCCESS) {
      aluminos_nvk_texture_destroy(s->device, &p->texture); free(p->damage); free(p); return result;
   }
   p->next = s->surfaces; s->surfaces = p; *out = p;
   return VK_SUCCESS;
}

static VkResult import_window_image(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_published_image *publication, VkImage *image, VkDeviceMemory *memory)
{
   VkDeviceMemory handle=aluminos_desktop_nvk_backing(publication);
   if (!handle) return VK_ERROR_INVALID_EXTERNAL_HANDLE;
   struct nvk_device_memory *src=nvk_device_memory_from_handle(handle);
   struct vk_image *original=&nvk_image_from_handle(publication->image)->vk;
   struct nvk_device *dst=nvk_device_from_handle(s->device);
   if (src->vk.base.device!=original->base.device || original->format!=publication->format ||
       original->extent.width!=publication->width || original->extent.height!=publication->height)
      return VK_ERROR_INVALID_EXTERNAL_HANDLE;
   VkImageCreateInfo info={.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,.format=original->format,
      .imageType=original->image_type,.extent=original->extent,.samples=original->samples,
      .usage=original->usage,.tiling=original->tiling,.arrayLayers=original->array_layers,
      .mipLevels=original->mip_levels,.sharingMode=VK_SHARING_MODE_EXCLUSIVE};
   VkResult result=VK(s)->CreateImage(s->device,&info,NULL,image);
   if (result!=VK_SUCCESS) return result;
   VkMemoryRequirements req;
   VK(s)->GetImageMemoryRequirements(s->device,*image,&req);
   struct nvk_physical_device *pdev=nvk_device_physical_mut(dst);
   uint32_t type=src->vk.memory_type_index;
   struct nvkmd_mem *backing=NULL;
   if (type>=pdev->mem_type_count || !(req.memoryTypeBits & (1u<<type)) ||
       req.size>src->mem->size_B || !src->mem->va || src->mem->va->addr%req.alignment)
      result=VK_ERROR_INVALID_EXTERNAL_HANDLE;
   else result=aluminos_nvk_import_window_memory(dst->nvkmd,src->mem,&backing);
   if (result==VK_SUCCESS) {
      VkMemoryAllocateInfo allocation={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
         .allocationSize=backing->size_B,.memoryTypeIndex=type};
      struct nvk_device_memory *alias=vk_device_memory_create(&dst->vk,&allocation,NULL,sizeof(*alias));
      if (!alias) {nvkmd_mem_unref(backing);result=VK_ERROR_OUT_OF_HOST_MEMORY;}
      else {
         alias->mem=backing;
         p_atomic_add(&pdev->mem_heaps[pdev->mem_types[type].heapIndex].used,backing->size_B);
         *memory=nvk_device_memory_to_handle(alias);
         result=VK(s)->BindImageMemory(s->device,*image,*memory,0);
      }
   }
   if (result!=VK_SUCCESS) {
      VK(s)->DestroyImage(s->device,*image,NULL);
      if (*memory) VK(s)->FreeMemory(s->device,*memory,NULL);
      *image=VK_NULL_HANDLE; *memory=VK_NULL_HANDLE;
   }
   return result;
}

VkResult aluminos_nvk_scene_import(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_published_image *image, struct aluminos_nvk_surface **out)
{
   if (!out) return VK_ERROR_UNKNOWN;
   *out=NULL;
   if (!s || s->failed || s->recording || s->pending) return VK_ERROR_UNKNOWN;
   if (!image || !image->image || !image->owner || !image->poll_ready || !image->release ||
       !image->width || !image->height || image->width>8192 || image->height>8192 ||
       (image->format!=VK_FORMAT_R8G8B8A8_UNORM && image->format!=VK_FORMAT_B8G8R8A8_UNORM)) return VK_ERROR_FORMAT_NOT_SUPPORTED;
   VkResult result=image->poll_ready(image->owner);
   if (result!=VK_SUCCESS) return result;
   struct aluminos_nvk_surface *p=calloc(1,sizeof(*p));
   if (!p) return VK_ERROR_OUT_OF_HOST_MEMORY;
   p->texture.image=image->image;p->texture.width=image->width;p->texture.height=image->height;
   p->texture.layout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
   if (nvk_image_from_handle(image->image)->vk.base.device!=vk_device_from_handle(s->device)) {
      result=import_window_image(s,image,&p->texture.image,&p->alias_memory);
      if (result!=VK_SUCCESS) {free(p);return result;}
   }
   VkImageViewCreateInfo view={.sType=VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image=p->texture.image,.viewType=VK_IMAGE_VIEW_TYPE_2D,.format=image->format,
      .subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   if (aluminos_desktop_opaque_image(image)) view.components.a = VK_COMPONENT_SWIZZLE_ONE;
   result=VK(s)->CreateImageView(s->device,&view,NULL,&p->texture.view);
   if (result==VK_SUCCESS) result=aluminos_nvk_compositor_bind(s->device,&s->compositor,&p->texture,&p->set);
   if (result!=VK_SUCCESS) {
      if (p->texture.view) VK(s)->DestroyImageView(s->device,p->texture.view,NULL);
      if (p->alias_memory) {
         VK(s)->DestroyImage(s->device,p->texture.image,NULL);
         VK(s)->FreeMemory(s->device,p->alias_memory,NULL);
      }
      free(p);return result;
   }
   p->external_owner=image->owner;p->external_release=image->release;
   p->next=s->surfaces;s->surfaces=p;*out=p;
   return VK_SUCCESS;
}

static bool owned(struct aluminos_nvk_scene *s, struct aluminos_nvk_surface *p)
{
   for (struct aluminos_nvk_surface *q = s->surfaces; q; q = q->next) if (p == q) return true;
   return false;
}

VkResult aluminos_nvk_scene_release(struct aluminos_nvk_scene *s, struct aluminos_nvk_surface *p)
{
   /* Release before begin: the previous frame has completed and the current
    * command buffer cannot refer to this descriptor or image. */
   if (s->recording || s->pending || s->failed) return VK_ERROR_DEVICE_LOST;
   for (uint32_t i=0;i<s->output_count;i++)
      if (s->outputs[i].current_surface==p || s->outputs[i].next_surface==p) return VK_NOT_READY;
   struct aluminos_nvk_surface **link = &s->surfaces;
   while (*link && *link != p) link = &(*link)->next;
   if (!*link) return VK_ERROR_UNKNOWN;
   VkResult result = p->set ? aluminos_nvk_compositor_unbind(s->device, &s->compositor, p->set) : VK_SUCCESS;
   if (result != VK_SUCCESS) { s->failed = true; return result; }
   *link = p->next;
   destroy_surface(s,p);
   return VK_SUCCESS;
}

VkResult aluminos_nvk_scene_upload(struct aluminos_nvk_scene *s, struct aluminos_nvk_surface *p,
   const void *pixels, size_t bytes, size_t stride, uint64_t *copied)
{
   *copied = 0;
   if (!s->recording || s->failed || !owned(s, p) || p->uploaded || p->external_release || p->present_image) return VK_ERROR_UNKNOWN;
   uint32_t w = p->texture.width, h = p->texture.height, count = 0;
   if (!pixels || stride < (size_t)w * 4 || stride > SIZE_MAX / h || bytes < (h - 1) * stride + (size_t)w * 4)
      return VK_ERROR_UNKNOWN;
   if (p->texture.layout == VK_IMAGE_LAYOUT_UNDEFINED)
      p->damage[count++] = (struct aluminos_nvk_texture_rect){0, 0, w, h};
   else for (uint32_t y = 0; y < h; y += 32) for (uint32_t x = 0; x < w; x += 32) {
      uint32_t rw = w - x < 32 ? w - x : 32, rh = h - y < 32 ? h - y : 32;
      bool dirty = false;
      for (uint32_t row = y; row < y + rh && !dirty; row++)
         dirty = memcmp((const char *)pixels + row * stride + x * 4,
                        (const char *)p->texture.mapped + ((size_t)row * w + x) * 4, rw * 4) != 0;
      if (dirty) p->damage[count++] = (struct aluminos_nvk_texture_rect){x, y, rw, rh};
   }
   VkResult result = aluminos_nvk_texture_upload(s->device, s->cmd, &p->texture, pixels, bytes, stride, p->damage, count, copied);
   if (result == VK_SUCCESS) p->uploaded = true;
   else s->failed = true;
   return result;
}

static bool direct_present_eligible(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws,uint32_t count)
{
   return count == 1 && !draws[0].layer && draws[0].surface && draws[0].surface->present_image &&
      (!draws[0].surface->direct_only || draws[0].surface->direct_output==s->current_output) &&
      draws[0].x == 0 && draws[0].y == 0 &&
      draws[0].width == target(s)->width && draws[0].height == target(s)->height &&
      draws[0].source_x == 0 && draws[0].source_y == 0 &&
      draws[0].surface->texture.width == target(s)->width &&
      draws[0].surface->texture.height == target(s)->height &&
      draws[0].color[0] == 1 && draws[0].color[1] == 1 &&
      draws[0].color[2] == 1 && draws[0].color[3] == 1 &&
      nvk_image_from_handle(draws[0].surface->texture.image)->vk.format == output_scanout(s,s->current_output)->info.format &&
      (nvk_image_from_handle(draws[0].surface->texture.image)->vk.usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
}

static bool record_direct_present_copy(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws,uint32_t count)
{
   if (!direct_present_eligible(s,draws,count)) return false;
   VkImageMemoryBarrier source={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .srcAccessMask=VK_ACCESS_MEMORY_WRITE_BIT,.dstAccessMask=VK_ACCESS_TRANSFER_READ_BIT,
      .oldLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,.newLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
      .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
      .image=draws[0].surface->texture.image,
      .subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   VK(s)->CmdPipelineBarrier(s->cmd,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,VK_PIPELINE_STAGE_TRANSFER_BIT,
      0,0,NULL,0,NULL,1,&source);
   if (s->timestamps) VK(s)->CmdWriteTimestamp(s->cmd,VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,s->timestamps,1);
   VkBufferImageCopy copy={.bufferRowLength=output_scanout(s,s->current_output)->info.pitch/4,
      .imageSubresource={VK_IMAGE_ASPECT_COLOR_BIT,0,0,1},
      .imageExtent={target(s)->width,target(s)->height,1}};
   VK(s)->CmdCopyImageToBuffer(s->cmd,source.image,VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
      output_scanout(s,s->current_output)->buffer,1,&copy);
   source.srcAccessMask=VK_ACCESS_TRANSFER_READ_BIT;
   source.dstAccessMask=VK_ACCESS_MEMORY_READ_BIT;
   source.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
   source.newLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
   VK(s)->CmdPipelineBarrier(s->cmd,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
      0,0,NULL,0,NULL,1,&source);
   return true;
}

static void slot_include_rect(struct aluminos_nvk_scanout *slot, struct aluminos_nvk_scanout_rect r)
{
   if (!r.width || !r.height || slot->dirty_full) return;
   for (;;) {
      bool merged = false;
      for (uint32_t k = 0; k < slot->dirty_count; k++) {
         struct aluminos_nvk_scanout_rect e = slot->dirty_rects[k];
         if (r.x <= e.x + e.width && e.x <= r.x + r.width &&
             r.y <= e.y + e.height && e.y <= r.y + r.height) {
            uint32_t x0 = MIN2(r.x, e.x), y0 = MIN2(r.y, e.y);
            uint32_t x1 = MAX2(r.x + r.width, e.x + e.width);
            uint32_t y1 = MAX2(r.y + r.height, e.y + e.height);
            r = (struct aluminos_nvk_scanout_rect){ x0, y0, x1 - x0, y1 - y0 };
            slot->dirty_rects[k] = slot->dirty_rects[--slot->dirty_count];
            merged = true;
            break;
         }
      }
      if (!merged) break;
   }
   if (slot->dirty_count < ALUMINOS_NVK_MAX_DIRTY_RECTS) {
      slot->dirty_rects[slot->dirty_count++] = r;
   } else {
      slot->dirty_full = true;
      slot->dirty_count = 0;
   }
}

VkResult aluminos_nvk_scene_submit(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws, uint32_t count)
{
   struct aluminos_nvk_scanout_rect full = { 0, 0, target(s)->width, target(s)->height };
   return aluminos_nvk_scene_submit_rects(s, draws, count, &full, 1);
}

VkResult aluminos_nvk_scene_submit_rows(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws, uint32_t count, uint32_t first, uint32_t end)
{
   if (!s->recording || s->failed) return VK_ERROR_DEVICE_LOST;
   if (first >= end || end > target(s)->height) return VK_ERROR_INITIALIZATION_FAILED;
   struct aluminos_nvk_scanout_rect band = { 0, first, target(s)->width, end - first };
   return aluminos_nvk_scene_submit_rects(s, draws, count, &band, 1);
}

VkResult aluminos_nvk_scene_submit_rects(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws, uint32_t count,
   const struct aluminos_nvk_scanout_rect *rects, uint32_t rect_count)
{
   if (!s->recording || s->failed || (count && !draws)) return VK_ERROR_DEVICE_LOST;
   struct aluminos_nvk_scanout_rect full = { 0, 0, target(s)->width, target(s)->height };
   if (s->outputs[s->current_output].redraw_after_direct) {
      rects = &full;
      rect_count = 1;
      s->outputs[s->current_output].redraw_after_direct = false;
   }
   if (!rect_count || !rects) return VK_ERROR_INITIALIZATION_FAILED;
   for (uint32_t i = 0; i < rect_count; i++) {
      if (!rects[i].width || !rects[i].height ||
          rects[i].x >= target(s)->width || rects[i].y >= target(s)->height ||
          rects[i].width > target(s)->width - rects[i].x ||
          rects[i].height > target(s)->height - rects[i].y)
         return VK_ERROR_INITIALIZATION_FAILED;
   }
   struct aluminos_nvk_scanout_pool *pool=&s->outputs[s->current_output].scanouts;
   for (uint32_t i=0;i<pool->count;i++) {
      struct aluminos_nvk_scanout *slot=&pool->slots[i];
      if (!slot->initialized) {
         slot->dirty_full = true;
         slot->dirty_count = 0;
      } else {
         for (uint32_t r = 0; r < rect_count; r++) slot_include_rect(slot, rects[r]);
      }
   }
   struct aluminos_nvk_scanout *slot=output_scanout(s,s->current_output);
   struct aluminos_nvk_rect submit_rects[ALUMINOS_NVK_MAX_DIRTY_RECTS];
   uint32_t submit_count = 0;
   if (slot->dirty_full || !slot->dirty_count) {
      submit_rects[0] = (struct aluminos_nvk_rect){ 0, 0, target(s)->width, target(s)->height };
      submit_count = 1;
   } else {
      for (uint32_t r = 0; r < slot->dirty_count; r++) {
         submit_rects[r] = (struct aluminos_nvk_rect){
            slot->dirty_rects[r].x, slot->dirty_rects[r].y,
            slot->dirty_rects[r].width, slot->dirty_rects[r].height
         };
      }
      submit_count = slot->dirty_count;
   }
   VkResult result;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) { fprintf(stderr, "NVK scene " #call " failed: %d\n", result); goto fail; } } while (0)
   if (count > s->draw_capacity) {
      if ((size_t)count > SIZE_MAX / sizeof(*s->draws)) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto fail; }
      void *grown = realloc(s->draws, count * sizeof(*s->draws));
      if (!grown) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto fail; }
      s->draws = grown; s->draw_capacity = count;
   }
   for (uint32_t i = 0; i < count; i++) {
      const struct aluminos_nvk_scene_draw *d = &draws[i];
      if (d->surface && (!owned(s, d->surface) || d->surface->texture.layout != VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL ||
          (d->surface->direct_only && !direct_present_eligible(s,draws,count)))) {
         result = VK_ERROR_UNKNOWN; goto fail;
      }
      s->draws[i] = (struct aluminos_nvk_draw){ .x = d->x, .y = d->y, .width = d->width, .height = d->height,
         .source_x = d->source_x, .source_y = d->source_y, .layer=d->layer, .opacity=d->opacity,
         .source_width = d->surface ? d->surface->texture.width : 0,
         .source_height = d->surface ? d->surface->texture.height : 0,
         .texture = d->surface ? d->surface->set : VK_NULL_HANDLE };
      memcpy(s->draws[i].color, d->color, sizeof(d->color));
   }
   if (!record_direct_present_copy(s,draws,count)) {
      /* Present waits have already been enqueued on this same queue. Keep all
       * layout transitions and sampling ordered after them, without a CPU wait. */
      for (uint32_t i=0;i<count;i++) {
         struct aluminos_nvk_surface *p=draws[i].surface;
         if (!p || !p->present_image || p->transitioned) continue;
         VkImageMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            .srcAccessMask=VK_ACCESS_MEMORY_WRITE_BIT,.dstAccessMask=VK_ACCESS_SHADER_READ_BIT,
            .oldLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,.newLayout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
            .image=p->texture.image,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
         VK(s)->CmdPipelineBarrier(s->cmd,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,0,0,NULL,0,NULL,1,&barrier);
         p->transitioned=true;
      }
      CHECK(aluminos_nvk_compositor_record_groups_rects(s->device, s->cmd, &s->heaps, &s->compositor, target(s), s->draws, count, submit_rects, submit_count));
      for (struct aluminos_nvk_surface *p=s->surfaces;p;p=p->next) if(p->transitioned) {
         VkImageMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            .srcAccessMask=VK_ACCESS_SHADER_READ_BIT,.dstAccessMask=VK_ACCESS_MEMORY_READ_BIT,
            .oldLayout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,.newLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
            .image=p->texture.image,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
         VK(s)->CmdPipelineBarrier(s->cmd,VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,0,0,NULL,0,NULL,1,&barrier);
         p->transitioned=false;
      }
      if (s->timestamps) VK(s)->CmdWriteTimestamp(s->cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, s->timestamps, 1);
      VkBufferImageCopy copies[ALUMINOS_NVK_MAX_DIRTY_RECTS];
      for (uint32_t r = 0; r < submit_count; r++) {
         copies[r] = (VkBufferImageCopy){
            .bufferRowLength = slot->info.pitch / 4,
            .bufferOffset = (VkDeviceSize)submit_rects[r].y * slot->info.pitch + (VkDeviceSize)submit_rects[r].x * 4,
            .imageOffset = {(int32_t)submit_rects[r].x, (int32_t)submit_rects[r].y, 0},
            .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
            .imageExtent = {submit_rects[r].width, submit_rects[r].height, 1},
         };
      }
      VK(s)->CmdCopyImageToBuffer(s->cmd, target(s)->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, output_scanout(s,s->current_output)->buffer, submit_count, copies);
   }
   VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_MEMORY_READ_BIT };
   VK(s)->CmdPipelineBarrier(s->cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
      0, 1, &barrier, 0, NULL, 0, NULL);
   if (s->timestamps) VK(s)->CmdWriteTimestamp(s->cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, s->timestamps, 2);
   CHECK(VK(s)->EndCommandBuffer(s->cmd));
   CHECK(VK(s)->ResetFences(s->device, 1, &s->fence));
   VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &s->cmd };
   /* A failed publication is quarantined, never canceled as an unsubmitted
    * checkout while GPU writes may still reference the scanout. */
   s->outputs[s->current_output].scanouts.writing=true;
   CHECK(VK(s)->QueueSubmit(s->queue, 1, &submit, s->fence));
   slot->initialized=true; slot->dirty_full=false; slot->dirty_count=0;
   s->recording = false; s->pending = true; s->rendering = true; s->outputs[s->current_output].pending=true;
   return VK_SUCCESS;
fail:
   s->failed = true;
   return result;
#undef CHECK
}

VkResult aluminos_nvk_scene_import_present(struct aluminos_nvk_scene *s, VkImage image,
   uint32_t output, struct aluminos_nvk_surface **out)
{
   if (!out) return VK_ERROR_INITIALIZATION_FAILED;
   *out=NULL;
   if (!s || !image || s->failed || s->recording || s->pending || output>=s->output_count)
      return VK_ERROR_INITIALIZATION_FAILED;
   struct vk_image *source=&nvk_image_from_handle(image)->vk;
   if (source->base.device!=&nvk_device_from_handle(s->device)->vk || source->image_type!=VK_IMAGE_TYPE_2D ||
       source->samples!=VK_SAMPLE_COUNT_1_BIT || source->array_layers!=1 || source->mip_levels!=1 ||
       !(source->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
       (source->format!=VK_FORMAT_R8G8B8A8_UNORM && source->format!=VK_FORMAT_B8G8R8A8_UNORM)) return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct aluminos_nvk_surface *p=calloc(1,sizeof(*p));
   if (!p) return VK_ERROR_OUT_OF_HOST_MEMORY;
   p->present_image=true;
   p->texture.image=image;p->texture.width=source->extent.width;p->texture.height=source->extent.height;
   p->texture.layout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
   /* The WSI adapter owns this entire output. Matching transfer-capable images
    * are copied directly and need no sampled view or descriptor allocation. */
   const struct aluminos_nvk_target *output_target=output ? &s->outputs[output].target : &s->compositor.target;
   p->direct_only=source->format==s->compositor.format &&
      source->extent.width==output_target->width && source->extent.height==output_target->height &&
      (source->usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
   p->direct_output=output;
   if (p->direct_only) {
      p->next=s->surfaces;s->surfaces=p;*out=p;return VK_SUCCESS;
   }
   VkImageViewCreateInfo view={.sType=VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,.image=image,
      .viewType=VK_IMAGE_VIEW_TYPE_2D,.format=source->format,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   VkResult result=VK(s)->CreateImageView(s->device,&view,NULL,&p->texture.view);
   if (result==VK_SUCCESS) result=aluminos_nvk_compositor_bind(s->device,&s->compositor,&p->texture,&p->set);
   if (result!=VK_SUCCESS) {if(p->texture.view)VK(s)->DestroyImageView(s->device,p->texture.view,NULL);free(p);return result;}
   p->next=s->surfaces;s->surfaces=p;*out=p;return VK_SUCCESS;
}

VkResult aluminos_nvk_scene_render_ready(struct aluminos_nvk_scene *s)
{
   if (s->failed) return VK_ERROR_DEVICE_LOST;
   if (s->recording) return VK_NOT_READY;
   if (s->rendering) {
      VkResult result = VK(s)->GetFenceStatus(s->device, s->fence);
      if (result == VK_NOT_READY) return result;

      if (result == VK_SUCCESS && s->timestamps) {
         uint64_t ticks[3];
         /* Fence completion already covers these queries. Never add WAIT_BIT. */
         result = VK(s)->GetQueryPoolResults(s->device, s->timestamps, 0, 3,
            sizeof(ticks), ticks, sizeof(uint64_t), VK_QUERY_RESULT_64_BIT);
         if (result == VK_NOT_READY) return result;
         if (result == VK_SUCCESS) {
            if (!aluminos_nvk_timestamp_ns(ticks[0], ticks[1], s->timestamp_bits, s->timestamp_period, &s->gpu_render_ns) ||
                !aluminos_nvk_timestamp_ns(ticks[1], ticks[2], s->timestamp_bits, s->timestamp_period, &s->gpu_copy_ns))
               result = VK_ERROR_UNKNOWN;
            else s->timing_valid = true;
         }
      }
      if (result == VK_SUCCESS) result = aluminos_nvk_present_pool_begin(s->device,&s->outputs[s->current_output].scanouts,s->present_mode);
      if (result != VK_SUCCESS) {s->failed = true; return result;}
      s->outputs[s->current_output].timing_valid=s->timing_valid;
      s->outputs[s->current_output].gpu_render_ns=s->gpu_render_ns;
      s->outputs[s->current_output].gpu_copy_ns=s->gpu_copy_ns;
      s->rendering = false;s->pending=false;
   }
   return VK_SUCCESS;
}
VkResult aluminos_nvk_scene_poll(struct aluminos_nvk_scene *s, uint64_t *stamp)
{
   return aluminos_nvk_scene_poll_output(s,0,stamp);
}
VkResult aluminos_nvk_scene_poll_output(struct aluminos_nvk_scene *s, uint32_t index, uint64_t *stamp)
{
   if (s->failed || index>=s->output_count || !s->outputs[index].pending) return VK_ERROR_UNKNOWN;
   struct scene_output *out=&s->outputs[index];
   if (out->direct_flip) {
      struct nvkmd_dev *dev=nvk_device_from_handle(s->device)->nvkmd;
      VkResult r=aluminos_nvk_direct_poll(dev,index,stamp);
      if (r==VK_SUCCESS && out->current_context) r=aluminos_nvk_direct_unregister(dev,out->current_context);
      if (r==VK_SUCCESS) {
         out->current_context=out->next_context;out->next_context=0;
         out->current_surface=out->next_surface;out->next_surface=NULL;
         out->pending=false;out->direct_flip=false;s->completed_output=index;
      } else if (r!=VK_NOT_READY) s->failed=true;
      return r;
   }
   if (s->rendering && s->current_output==index) {
      VkResult result=aluminos_nvk_scene_render_ready(s);
      if (result!=VK_SUCCESS) return result;
   }
   VkResult result = aluminos_nvk_present_pool_poll(s->device,&s->outputs[index].scanouts,stamp);
   if (result == VK_SUCCESS) {s->outputs[index].pending=false;s->completed_output=index;}
   else if (result != VK_NOT_READY) s->failed = true;
   return result;
}
VkResult aluminos_nvk_scene_gpu_times(struct aluminos_nvk_scene *s, uint64_t *render, uint64_t *copy)
{
   if (!s || !render || !copy || s->failed) return VK_ERROR_UNKNOWN;
   const struct scene_output *output=&s->outputs[s->completed_output];
   if (!output->timing_valid || output->pending || s->recording) return VK_NOT_READY;
   *render = output->gpu_render_ns; *copy = output->gpu_copy_ns;
   return VK_SUCCESS;
}

VkResult aluminos_nvk_scene_present(struct aluminos_nvk_scene *s,
   const struct aluminos_nvk_scene_draw *draws, uint32_t count, uint64_t *stamp)
{
   VkResult result = aluminos_nvk_scene_submit(s, draws, count);
   if (result != VK_SUCCESS) return result;
   return wait_scene(s,0,stamp);
}

VkResult aluminos_nvk_scene_pending_submission(struct aluminos_nvk_scene *s, uint64_t *serial, uint64_t *refs)
{
   if (!s->rendering || !s->pending || s->failed) return VK_ERROR_UNKNOWN;
   return aluminos_nvk_pending_submission(nvk_device_from_handle(s->device)->nvkmd, serial, refs);
}

/* Diagnostic only: read the presented display-owned allocation. Production
 * composition never maps or reads back final pixels. */
VkResult aluminos_nvk_scene_readback(struct aluminos_nvk_scene *s, void *out, size_t bytes, size_t stride)
{
   if (s->recording || s->pending || s->outputs[s->current_output].pending || s->failed || !output_scanout(s,s->current_output) || !output_scanout(s,s->current_output)->buffer || !out || stride < target(s)->width * 4 ||
       stride > SIZE_MAX / target(s)->height || bytes < stride * target(s)->height) return VK_ERROR_UNKNOWN;
   VkBuffer buffer = VK_NULL_HANDLE;
   VkDeviceMemory memory = VK_NULL_HANDLE;
   void *mapped = NULL;
   VkResult result;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) goto finish; } while (0)
   VkBufferCreateInfo info = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = output_scanout(s,s->current_output)->info.size, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
   CHECK(VK(s)->CreateBuffer(s->device, &info, NULL, &buffer));
   VkMemoryRequirements requirements;
   VK(s)->GetBufferMemoryRequirements(s->device, buffer, &requirements);
   uint32_t type = UINT32_MAX;
   for (uint32_t i = 0; i < s->heaps.memoryTypeCount; i++)
      if ((requirements.memoryTypeBits & (1u << i)) &&
          (s->heaps.memoryTypes[i].propertyFlags & (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) ==
          (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) { type = i; break; }
   if (type == UINT32_MAX) { result = VK_ERROR_FEATURE_NOT_PRESENT; goto finish; }
   VkMemoryAllocateInfo allocation = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize = requirements.size, .memoryTypeIndex = type };
   CHECK(VK(s)->AllocateMemory(s->device, &allocation, NULL, &memory));
   CHECK(VK(s)->BindBufferMemory(s->device, buffer, memory, 0));
   CHECK(VK(s)->MapMemory(s->device, memory, 0, info.size, 0, &mapped));
   CHECK(VK(s)->ResetCommandBuffer(s->cmd, 0));
   VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
   CHECK(VK(s)->BeginCommandBuffer(s->cmd, &begin));
   VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT };
   VK(s)->CmdPipelineBarrier(s->cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
      0, 1, &barrier, 0, NULL, 0, NULL);
   VkBufferCopy copy = {.size = info.size};
   VK(s)->CmdCopyBuffer(s->cmd, output_scanout(s,s->current_output)->buffer, buffer, 1, &copy);
   barrier.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
   VK(s)->CmdPipelineBarrier(s->cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
      0, 1, &barrier, 0, NULL, 0, NULL);
   CHECK(VK(s)->EndCommandBuffer(s->cmd));
   CHECK(VK(s)->ResetFences(s->device, 1, &s->fence));
   VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &s->cmd };
   CHECK(VK(s)->QueueSubmit(s->queue, 1, &submit, s->fence));
   CHECK(VK(s)->WaitForFences(s->device, 1, &s->fence, VK_TRUE, 2000000000ull));
   for (uint32_t y = 0; y < target(s)->height; y++)
      memcpy((char *)out + y * stride, (char *)mapped + y * output_scanout(s,s->current_output)->info.pitch, target(s)->width * 4);
finish:
   if (result != VK_SUCCESS) s->failed = true;
   if (mapped) VK(s)->UnmapMemory(s->device, memory);
   if (buffer) VK(s)->DestroyBuffer(s->device, buffer, NULL);
   if (memory) VK(s)->FreeMemory(s->device, memory, NULL);
   return result;
#undef CHECK
}

VkResult aluminos_nvk_scene_readback_output(struct aluminos_nvk_scene *s, uint32_t index, void *out, size_t bytes, size_t stride)
{
   if (index>=s->output_count || s->rendering || s->recording) return VK_ERROR_UNKNOWN;
   uint32_t previous=s->current_output;s->current_output=index;
   VkResult result=aluminos_nvk_scene_readback(s,out,bytes,stride);
   s->current_output=previous;return result;
}

VkResult aluminos_nvk_scene_skia_context(struct aluminos_nvk_scene *s, struct aluminos_skia_context *out)
{
   if (!s || !out || s->recording || s->pending || s->failed) return VK_ERROR_UNKNOWN;
   PFN_vkEnumeratePhysicalDevices enumerate = (void *)nvk_GetInstanceProcAddr(s->instance, "vkEnumeratePhysicalDevices");
   uint32_t count=1;
   VkPhysicalDevice physical;
   VkResult result=enumerate(s->instance,&count,&physical);
   if(result!=VK_SUCCESS || count!=1) return VK_ERROR_INITIALIZATION_FAILED;
   *out=(struct aluminos_skia_context){s->instance,physical,s->device,s->queue,aluminos_nvk_instance_proc,
      (PFN_vkGetDeviceProcAddr)nvk_GetInstanceProcAddr(s->instance,"vkGetDeviceProcAddr")};
   out->width=target(s)->width;out->height=target(s)->height;
   struct aluminos_nvk_scanout_info mode;
   if (aluminos_nvk_present_info(s->device,&mode)!=VK_SUCCESS) return VK_ERROR_INITIALIZATION_FAILED;
   out->format=mode.format;
   out->sampler_ycbcr=VK_TRUE;
   out->video_queue=s->video_queue;out->video_queue_family=s->video_queue_family;
   return out->device_proc ? VK_SUCCESS : VK_ERROR_INITIALIZATION_FAILED;
}
