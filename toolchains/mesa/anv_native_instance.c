/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native.h"
#include <stdlib.h>
#include <stdio.h>
#include "util/cnd_monotonic.h"
#include "util/timespec.h"
#include "util/os_time.h"
#include "nvk_native_composite.h"
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "native_instance_proc.h"
#include "nvk_native_swapchain.h"
#include "native_video_qualification.h"

_Static_assert(sizeof(struct aluminos_intel_device_snapshot) == 64, "snapshot ABI");
_Static_assert(offsetof(struct aluminos_intel_device_snapshot, timestamp_frequency) == 24, "clock ABI");
_Static_assert(offsetof(struct aluminos_intel_device_snapshot, hwconfig) == 48, "HWCONFIG ABI");

VkResult
aluminos_anv_create_instance(struct aluminos_anv_owner *owner,
                             const struct aluminos_intel_device_snapshot *snapshot, bool worker_access,
                             const VkInstanceCreateInfo *create_info,
                             const VkAllocationCallbacks *allocator,
                             VkInstance *output)
{
   if (!owner || !create_info || !output)
      return VK_ERROR_INITIALIZATION_FAILED;
   struct intel_device_info info;
   if (!aluminos_intel_device_info(snapshot, &info))
      return VK_ERROR_INCOMPATIBLE_DRIVER;
   if (aluminos_anv_owner_claim(owner) != ANV_NATIVE_OK)
      return VK_ERROR_INITIALIZATION_FAILED;
   VkInstance handle;
   VkResult result = anv_CreateInstance(create_info, allocator, &handle);
   if (result != VK_SUCCESS) {
      if (aluminos_anv_owner_unclaim(owner) != ANV_NATIVE_OK)
         aluminos_anv_owner_mark_lost(owner);
      return result;
   }
   struct anv_instance *instance = anv_instance_from_handle(handle);
   instance->native_owner = owner;
   instance->native_info = info;
   instance->native_vcs_ready = snapshot->vcs_ready;
   instance->native_worker_access = worker_access;
   *output = handle;
   return VK_SUCCESS;
}

void
aluminos_anv_release_instance_owner(struct aluminos_anv_owner *owner)
{
   if (owner && aluminos_anv_owner_unclaim(owner) != ANV_NATIVE_OK)
      aluminos_anv_owner_mark_lost(owner);
}

#define ANV_IMPORT_CACHE_SIZE 64
struct anv_import_cache {
   VkImage source_image;
   const struct anv_bo *source_bo;
   uint32_t source_gem_handle;
   uint32_t width, height;
   VkFormat format;
   bool opaque;
   bool in_use;
   VkImage alias_image;
   struct anv_bo *alias_bo;
   VkImageView view;
   VkDescriptorSet descriptor;
};
struct anv_publication {
   struct aluminos_anv_session *session;
   struct aluminos_nvk_published_image image;
   VkImageView view;
   VkImage alias_image;
   struct anv_bo *alias_bo;
   VkDescriptorSet descriptor;
   struct anv_import_cache *cached;
};
struct linear_output {
   VkBuffer buffer;
   VkDeviceMemory memory;
   void *mapped;
};
struct display_output {
   struct aluminos_nvk_target target;
   struct linear_output frames[2];
};
struct aluminos_anv_session {
   VkInstance instance;
   VkPhysicalDevice physical;
   VkDevice device;
   VkQueue queue, video_queue;
   struct aluminos_anv_owner *application_owner;
   aluminos_anv_import_read_fn retain_application;
   VkPhysicalDeviceMemoryProperties memory;
   struct aluminos_nvk_compositor compositor;
   struct display_output *outputs;
   size_t output_count;
   VkCommandPool pool;
   VkCommandBuffer command;
   VkFence fence;
   struct anv_import_cache import_cache[ANV_IMPORT_CACHE_SIZE];
   unsigned import_cache_next;
};

bool aluminos_anv_probe_h264(struct aluminos_anv_session *session)
{
   if (!session || !session->video_queue) return false;
   PFN_vkGetDeviceProcAddr lookup = (PFN_vkGetDeviceProcAddr)anv_GetInstanceProcAddr(session->instance, "vkGetDeviceProcAddr");
   if (!lookup || !lookup(session->device, "vkCmdDecodeVideoKHR") ||
       !lookup(session->device, "vkCreateVideoSessionKHR"))
      return false;
   return qualify_h264_frame(&anv_device_from_handle(session->device)->vk.dispatch_table,
      session->physical,session->device,session->queue,session->video_queue,0,1,&session->memory,
      anv_GetPhysicalDeviceVideoCapabilitiesKHR,anv_GetPhysicalDeviceFormatProperties2,NULL,NULL);
}

VkResult
aluminos_anv_session_open(struct aluminos_anv_owner *owner,
                         const struct aluminos_intel_device_snapshot *snapshot,
                         struct aluminos_anv_session **output)
{
   if (!output) return VK_ERROR_INITIALIZATION_FAILED;
   *output = NULL;
   VkInstance instance = VK_NULL_HANDLE;
   const VkApplicationInfo application = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "AluminOS Intel offscreen",
      .apiVersion = VK_API_VERSION_1_1,
   };
   const VkInstanceCreateInfo create = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &application,
   };
   VkResult result = aluminos_anv_create_instance(owner, snapshot, false, &create, NULL, &instance);
   if (result != VK_SUCCESS) return result;
   PFN_vkEnumeratePhysicalDevices enumerate = (void *)anv_GetInstanceProcAddr(instance, "vkEnumeratePhysicalDevices");
   PFN_vkGetPhysicalDeviceProperties properties = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceProperties");
   PFN_vkGetPhysicalDeviceMemoryProperties memory = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceMemoryProperties");
   PFN_vkGetPhysicalDeviceQueueFamilyProperties queues = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceQueueFamilyProperties");
   if (!enumerate || !properties || !memory || !queues) {
      result = VK_ERROR_INITIALIZATION_FAILED;
      goto done;
   }
   uint32_t count = 0;
   result = enumerate(instance, &count, NULL);
   if (result != VK_SUCCESS) goto done;
   if (count != 1) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
   VkPhysicalDevice physical;
   result = enumerate(instance, &count, &physical);
   if (result != VK_SUCCESS) goto done;
   VkPhysicalDeviceProperties props;
   VkPhysicalDeviceMemoryProperties mem;
   VkQueueFamilyProperties queue[2];
   properties(physical, &props);
   memory(physical, &mem);
   queues(physical, &count, NULL);
   if (count != (snapshot->vcs_ready ? 2u : 1u)) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
   queues(physical, &count, queue);
   if (props.vendorID != 0x8086 || props.deviceID != snapshot->pci_id ||
       props.apiVersion < VK_API_VERSION_1_3 || mem.memoryHeapCount != 1 ||
       mem.memoryHeaps[0].size != snapshot->memory_size || queue[0].queueCount != 1 ||
       !(queue[0].queueFlags & VK_QUEUE_GRAPHICS_BIT) ||
       (count == 2 && !(queue[1].queueFlags & VK_QUEUE_VIDEO_DECODE_BIT_KHR)))
      result = VK_ERROR_INITIALIZATION_FAILED;
   if (result == VK_SUCCESS) {
      const float priority = 0.5f;
      VkDeviceQueueCreateInfo queue_info[2] = {{
         .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
         .queueFamilyIndex = 0, .queueCount = 1, .pQueuePriorities = &priority,
      }};
      queue_info[1] = queue_info[0];
      queue_info[1].queueFamilyIndex = 1;
      const char *video_extensions[] = {
         VK_KHR_VIDEO_QUEUE_EXTENSION_NAME, VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME,
         VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME, VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME,
         VK_KHR_TIMELINE_SEMAPHORE_EXTENSION_NAME,
      };
      VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr = {
         .sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES, .samplerYcbcrConversion=VK_TRUE};
      VkPhysicalDeviceTimelineSemaphoreFeatures timeline = {
         .sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES, .pNext=&ycbcr, .timelineSemaphore=VK_TRUE};
      VkPhysicalDeviceSynchronization2Features sync = {
         .sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES, .pNext=&timeline, .synchronization2=VK_TRUE};
      const VkDeviceCreateInfo device_info = {
         .enabledExtensionCount = snapshot->vcs_ready ? ARRAY_SIZE(video_extensions) : 0,
         .ppEnabledExtensionNames = video_extensions, .pNext = snapshot->vcs_ready ? &sync : NULL,
         .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
         .queueCreateInfoCount = count, .pQueueCreateInfos = queue_info,
      };
      PFN_vkCreateDevice create_device = (void *)anv_GetInstanceProcAddr(instance, "vkCreateDevice");
      PFN_vkGetDeviceProcAddr device_proc = (void *)anv_GetInstanceProcAddr(instance, "vkGetDeviceProcAddr");
      if (!create_device || !device_proc) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
      VkDevice device = VK_NULL_HANDLE;
      result = create_device(physical, &device_info, NULL, &device);
      if (result != VK_SUCCESS) goto done;
      const char *const required[] = {
         "vkBindBufferMemory2", "vkBindImageMemory2", "vkGetBufferMemoryRequirements2",
         "vkGetImageMemoryRequirements2", "vkGetDeviceQueue2",
      };
      for (unsigned i = 0; i < ARRAY_SIZE(required); i++) {
         if (!device_proc(device, required[i])) {
            fprintf(stderr, "ANV missing core command %s\n", required[i]);
            anv_DestroyDevice(device, NULL);
            result = VK_ERROR_INITIALIZATION_FAILED;
            goto done;
         }
      }
      PFN_vkGetDeviceQueue get_queue = (void *)device_proc(device, "vkGetDeviceQueue");
      PFN_vkDeviceWaitIdle wait_idle = (void *)device_proc(device, "vkDeviceWaitIdle");
      if (!get_queue || !wait_idle) {
         result = VK_ERROR_INITIALIZATION_FAILED;
      } else {
         VkQueue queue_handle = VK_NULL_HANDLE;
         get_queue(device, 0, 0, &queue_handle);
         VkQueue video = VK_NULL_HANDLE;
         if (snapshot->vcs_ready) get_queue(device, 1, 0, &video);
         result = queue_handle && (!snapshot->vcs_ready || video) ? wait_idle(device) : VK_ERROR_INITIALIZATION_FAILED;
         if (result == VK_SUCCESS) {
            struct aluminos_anv_session *session = malloc(sizeof(*session));
            if (session) {
               *session = (struct aluminos_anv_session){.instance=instance, .physical=physical, .device=device, .queue=queue_handle, .video_queue=video, .memory=mem};
               *output = session;
               return VK_SUCCESS;
            }
            result = VK_ERROR_OUT_OF_HOST_MEMORY;
         }
      }
      anv_DestroyDevice(device, NULL);
   }
 done:
   anv_DestroyInstance(instance, NULL);
   return result;
}

static void release_readback(struct aluminos_anv_session *session)
{
   VkDevice device = session->device;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   if (session->fence) vk->DestroyFence(device, session->fence, NULL);
   if (session->pool) vk->DestroyCommandPool(device, session->pool, NULL);
}

static void release_output(VkDevice device, struct display_output *output)
{
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   for (unsigned i=0; i<2; i++) {
      struct linear_output *o=&output->frames[i];
      if (o->mapped) vk->UnmapMemory(device,o->memory);
      if (o->buffer) vk->DestroyBuffer(device,o->buffer,NULL);
      if (o->memory) vk->FreeMemory(device,o->memory,NULL);
   }
   aluminos_nvk_target_destroy(device, &output->target);
}

static void flush_import_cache(struct aluminos_anv_session *s);

void
aluminos_anv_session_close(struct aluminos_anv_session *session)
{
   VkDevice device = session->device;
   flush_import_cache(session);
   release_readback(session);
   for (size_t i=0; i<session->output_count; i++) release_output(device,&session->outputs[i]);
   free(session->outputs);
   if (session->compositor.pass)
      aluminos_nvk_compositor_destroy(session->device, &session->compositor);
   anv_DestroyDevice(session->device, NULL);
   anv_DestroyInstance(session->instance, NULL);
   free(session);
}

int
aluminos_anv_session_probe_frame(struct aluminos_anv_session *session,
                                uint8_t *pixels, size_t capacity)
{
   for (unsigned generation = 0; generation < 2; generation++) {
      if (!aluminos_anv_render_qualification(session->device, session->queue,
                                            &session->memory, generation,
                                            generation == 1 ? pixels : NULL, capacity))
         return VK_ERROR_INITIALIZATION_FAILED;
   }
   return VK_SUCCESS;
}

static VkResult create_transfer_commands(struct aluminos_anv_session *session)
{
   VkDevice device=session->device;
   struct vk_device_dispatch_table *vk=&vk_device_from_handle(device)->dispatch_table;
   VkResult result;
   VkCommandPoolCreateInfo pool = {.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .flags=VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex=0};
   result = vk->CreateCommandPool(device, &pool, NULL, &session->pool);
   if (result != VK_SUCCESS) return result;
   VkCommandBufferAllocateInfo cmd = {.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool=session->pool, .level=VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount=1};
   result = vk->AllocateCommandBuffers(device, &cmd, &session->command);
   if (result != VK_SUCCESS) return result;
   VkFenceCreateInfo fence = {.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
   return vk->CreateFence(device, &fence, NULL, &session->fence);
}

static VkResult create_readback(struct aluminos_anv_session *session, struct linear_output *o, uint32_t width, uint32_t height)
{
   VkResult result;
   VkDevice device = session->device;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   VkDeviceSize bytes = (VkDeviceSize)width * height * 4;
   VkBufferCreateInfo buffer = {.sType=VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size=bytes, .usage=VK_BUFFER_USAGE_TRANSFER_DST_BIT, .sharingMode=VK_SHARING_MODE_EXCLUSIVE};
   result = vk->CreateBuffer(device, &buffer, NULL, &o->buffer);
   if (result != VK_SUCCESS) return result;
   VkMemoryRequirements requirements;
   vk->GetBufferMemoryRequirements(device, o->buffer, &requirements);
   const VkMemoryPropertyFlags flags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
   uint32_t index = 0;
   while (index < session->memory.memoryTypeCount &&
          (!(requirements.memoryTypeBits & (1u << index)) ||
           (session->memory.memoryTypes[index].propertyFlags & flags) != flags)) index++;
   if (index == session->memory.memoryTypeCount) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkMemoryAllocateInfo allocation = {.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize=requirements.size, .memoryTypeIndex=index};
   result = vk->AllocateMemory(device, &allocation, NULL, &o->memory);
   if (result != VK_SUCCESS) return result;
   result = vk->BindBufferMemory(device, o->buffer, o->memory, 0);
   if (result != VK_SUCCESS) return result;
   result = vk->MapMemory(device, o->memory, 0, bytes, 0, &o->mapped);
   if (result != VK_SUCCESS) return result;
   return VK_SUCCESS;
}

VkResult
aluminos_anv_session_create_compositor(struct aluminos_anv_session *session,
                                      uint32_t width, uint32_t height)
{
   if (session->compositor.pass)
      return VK_ERROR_INITIALIZATION_FAILED;
   VkResult result = aluminos_nvk_compositor_create(session->device, &session->memory,
                                         width, height, VK_FORMAT_B8G8R8A8_UNORM,
                                         4096, &session->compositor);
   if (result != VK_SUCCESS) return result;
   result = create_transfer_commands(session);
   if (result != VK_SUCCESS) return result;
   return aluminos_anv_session_add_output(session,width,height);
}

VkResult
aluminos_anv_session_add_output(struct aluminos_anv_session *session, uint32_t width, uint32_t height)
{
   if (!session->fence || !width || !height)
      return VK_ERROR_INITIALIZATION_FAILED;
   size_t n = session->output_count;
   if (n >= SIZE_MAX / sizeof(*session->outputs))
      return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct display_output *outputs = realloc(session->outputs,(n+1)*sizeof(*outputs));
   if (!outputs) return VK_ERROR_OUT_OF_HOST_MEMORY;
   session->outputs = outputs;
   struct display_output entry = {0};
   VkResult result;
   if (session->compositor.target.image) {
      entry.target = session->compositor.target;
      memset(&session->compositor.target,0,sizeof(entry.target));
   } else {
      result = aluminos_nvk_target_create(session->device,&session->memory,
                                          &session->compositor,width,height,&entry.target);
      if (result != VK_SUCCESS) return result;
   }
   for (unsigned i=0; i<2; i++) {
      result = create_readback(session,&entry.frames[i],width,height);
      if (result != VK_SUCCESS) {
         release_output(session->device,&entry);
         return result;
      }
   }
   outputs[n] = entry;
   session->output_count++;
   return VK_SUCCESS;
}

VkResult
aluminos_anv_application_surface(uint64_t token, VkInstance instance,
                                const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   return aluminos_wsi_application_surface(anv_GetInstanceProcAddr, token, instance, allocator, output);
}

static PFN_vkVoidFunction VKAPI_CALL
anv_skia_instance_proc(VkInstance instance, const char *name)
{
   return native_instance_proc(anv_GetInstanceProcAddr, instance, name);
}

VkResult
aluminos_anv_session_skia_context(struct aluminos_anv_session *session,
                                 struct aluminos_skia_context *out)
{
   if (!session || !out || !session->output_count || !session->fence)
      return VK_ERROR_INITIALIZATION_FAILED;
   const struct aluminos_nvk_target *target = &session->outputs[0].target;
   PFN_vkGetDeviceProcAddr device_proc =
      (PFN_vkGetDeviceProcAddr)anv_GetInstanceProcAddr(session->instance, "vkGetDeviceProcAddr");
   if (!device_proc)
      return VK_ERROR_INITIALIZATION_FAILED;
   *out = (struct aluminos_skia_context) {
      .instance = session->instance, .physical = session->physical,
      .device = session->device, .queue = session->queue,
      .instance_proc = anv_skia_instance_proc, .device_proc = device_proc,
      .width = target->width, .height = target->height, .format = session->compositor.format,
      .video_queue = session->video_queue,
      .sampler_ycbcr = session->video_queue != VK_NULL_HANDLE,
      .video_queue_family = session->video_queue ? 1 : VK_QUEUE_FAMILY_IGNORED,
   };
   return VK_SUCCESS;
}

static VkResult create_tiled_image(struct anv_device *, const VkImageCreateInfo *, struct anv_image **);

static VkResult import_tiled_image(struct anv_device *dst, struct anv_image *source,
                                   aluminos_anv_import_read_fn retain, struct anv_publication *pub)
{
   const struct anv_surface *surface = &source->planes[0].primary_surface;
   const struct anv_address address = source->bindings[ANV_IMAGE_MEMORY_BINDING_MAIN].address;
   if (source->n_planes != 1 || source->vk.mip_levels != 1 || source->vk.array_layers != 1 ||
       surface->memory_range.binding != ANV_IMAGE_MEMORY_BINDING_MAIN || surface->memory_range.offset ||
       surface->isl.tiling != ISL_TILING_4 || source->planes[0].aux_usage != ISL_AUX_USAGE_NONE ||
       !address.bo || address.offset)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   VkImageCreateInfo info = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .flags = VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT,
      .imageType = VK_IMAGE_TYPE_2D, .format = source->vk.format, .extent = source->vk.extent,
      .samples = VK_SAMPLE_COUNT_1_BIT, .mipLevels = 1, .arrayLayers = 1,
      .usage = VK_IMAGE_USAGE_SAMPLED_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
   };
   struct anv_image *alias;
   VkResult r = create_tiled_image(dst, &info, &alias);
   if (r != VK_SUCCESS) return r;
   pub->alias_image = anv_image_to_handle(alias);
   const struct anv_surface *target = &alias->planes[0].primary_surface;
   if (target->isl.format != surface->isl.format || target->isl.row_pitch_B != surface->isl.row_pitch_B ||
       target->isl.size_B != surface->isl.size_B || target->memory_range.binding != ANV_IMAGE_MEMORY_BINDING_MAIN ||
       target->memory_range.size > address.bo->size)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct anv_device *src = container_of(source->vk.base.device, struct anv_device, vk);
   r = aluminos_anv_import_read_bo(dst, src, address.bo, retain, &pub->alias_bo);
   if (r != VK_SUCCESS) return r;
   return aluminos_anv_bind_read_image(dst, alias, pub->alias_bo);
}

static void destroy_publication_view(struct aluminos_anv_session *s, struct anv_publication *p)
{
   struct anv_device *device = anv_device_from_handle(s->device);
   if (p->view) device->vk.dispatch_table.DestroyImageView(s->device, p->view, NULL);
   if (p->alias_image) anv_DestroyImage(s->device, p->alias_image, NULL);
   if (p->alias_bo) anv_device_release_bo(device, p->alias_bo);
}

VkResult
aluminos_anv_probe_window_import(struct aluminos_anv_session *consumer,
                                struct aluminos_anv_session *producer,
                                aluminos_anv_import_read_fn retain)
{
   VkImageCreateInfo info = {
      .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D,
      .format = VK_FORMAT_B8G8R8A8_UNORM, .extent = { 800, 600, 1 },
      .samples = VK_SAMPLE_COUNT_1_BIT, .mipLevels = 1, .arrayLayers = 1,
      .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
      .tiling = VK_IMAGE_TILING_OPTIMAL, .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
   };
   struct anv_image *source;
   VkResult result = create_tiled_image(anv_device_from_handle(producer->device), &info, &source);
   if (result != VK_SUCCESS) return result;
   VkImage image = anv_image_to_handle(source);
   VkDeviceMemory memory = VK_NULL_HANDLE;
   struct anv_publication pub = {0};
   result = aluminos_wsi_bind_image_memory(producer->device, image, false, &memory);
   if (result == VK_SUCCESS)
      result = import_tiled_image(anv_device_from_handle(consumer->device), source, retain, &pub);
   anv_DestroyImage(producer->device, image, NULL);
   if (memory) anv_FreeMemory(producer->device, memory, NULL);
   if (result == VK_SUCCESS) {
      VkImageViewCreateInfo view = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
         .image = pub.alias_image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = info.format,
         .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
      result = anv_CreateImageView(consumer->device, &view, NULL, &pub.view);
   }
   destroy_publication_view(consumer, &pub);
   return result;
}

static void evict_import_slot(struct aluminos_anv_session *s, struct anv_import_cache *slot)
{
   if (!slot->alias_bo && !slot->alias_image && !slot->view && !slot->descriptor) return;
   if (slot->descriptor)
      aluminos_nvk_compositor_unbind(s->device, &s->compositor, slot->descriptor);
   struct anv_device *device = anv_device_from_handle(s->device);
   if (slot->view) device->vk.dispatch_table.DestroyImageView(s->device, slot->view, NULL);
   if (slot->alias_image) anv_DestroyImage(s->device, slot->alias_image, NULL);
   if (slot->alias_bo) anv_device_release_bo(device, slot->alias_bo);
   memset(slot, 0, sizeof(*slot));
}

static void flush_import_cache(struct aluminos_anv_session *s)
{
   for (unsigned i = 0; i < ANV_IMPORT_CACHE_SIZE; i++)
      evict_import_slot(s, &s->import_cache[i]);
}

VkResult
aluminos_anv_session_import_read(struct aluminos_anv_session *s,
                           const struct aluminos_nvk_published_image *image,
                           aluminos_anv_import_read_fn retain, struct anv_publication **out)
{
   if (!out) return VK_ERROR_INITIALIZATION_FAILED;
   *out = NULL;
   if (!s || !s->fence || !image || !image->image || !image->owner ||
       !image->poll_ready || !image->release)
      return VK_ERROR_INITIALIZATION_FAILED;
   struct anv_image *source = anv_image_from_handle(image->image);
   bool foreign = source->vk.base.device != vk_device_from_handle(s->device);
   if ((foreign && !retain) ||
       source->vk.image_type != VK_IMAGE_TYPE_2D || source->vk.samples != VK_SAMPLE_COUNT_1_BIT ||
       source->vk.extent.width != image->width || source->vk.extent.height != image->height ||
       source->vk.format != image->format || !(source->vk.usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
       (image->format != VK_FORMAT_R8G8B8A8_UNORM && image->format != VK_FORMAT_B8G8R8A8_UNORM &&
        image->format != VK_FORMAT_R8G8B8A8_SRGB && image->format != VK_FORMAT_B8G8R8A8_SRGB))
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   VkResult result = image->poll_ready(image->owner);
   if (result != VK_SUCCESS) return result;
   struct anv_publication *p = calloc(1, sizeof(*p));
   if (!p) return VK_ERROR_OUT_OF_HOST_MEMORY;
   bool opaque = aluminos_desktop_opaque_image(image);
   if (foreign) {
      const struct anv_bo *src_bo = source->bindings[ANV_IMAGE_MEMORY_BINDING_MAIN].address.bo;
      uint32_t gem_handle = src_bo ? src_bo->gem_handle : 0;
      if (gem_handle) {
         for (unsigned i = 0; i < ANV_IMPORT_CACHE_SIZE; i++) {
            struct anv_import_cache *slot = &s->import_cache[i];
            if (!slot->in_use && slot->alias_bo && slot->source_image == image->image &&
                slot->source_bo == src_bo &&
                slot->source_gem_handle == gem_handle && slot->width == image->width &&
                slot->height == image->height && slot->format == image->format && slot->opaque == opaque) {
               slot->in_use = true;
               p->session = s;
               p->image = *image;
               p->view = slot->view;
               p->alias_image = slot->alias_image;
               p->alias_bo = slot->alias_bo;
               p->descriptor = slot->descriptor;
               p->cached = slot;
               *out = p;
               return VK_SUCCESS;
            }
         }
      }
   }
   struct anv_device *dst = anv_device_from_handle(s->device);
   struct vk_device_dispatch_table *vk = &dst->vk.dispatch_table;
   if (foreign) result = import_tiled_image(dst, source, retain, p);
   VkFormat view_format = image->format == VK_FORMAT_R8G8B8A8_SRGB ? VK_FORMAT_R8G8B8A8_UNORM :
      image->format == VK_FORMAT_B8G8R8A8_SRGB ? VK_FORMAT_B8G8R8A8_UNORM : image->format;
   VkImageViewCreateInfo info = {.sType=VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image=foreign ? p->alias_image : image->image, .viewType=VK_IMAGE_VIEW_TYPE_2D, .format=view_format,
      .subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   if (opaque) info.components.a = VK_COMPONENT_SWIZZLE_ONE;
   if (result == VK_SUCCESS) result = vk->CreateImageView(s->device, &info, NULL, &p->view);
   if (result == VK_SUCCESS) {
      struct aluminos_nvk_texture texture = {.view=p->view, .layout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
      result = aluminos_nvk_compositor_bind(s->device, &s->compositor, &texture, &p->descriptor);
      if (result == VK_ERROR_OUT_OF_POOL_MEMORY) {
         for (unsigned i = 0; i < ANV_IMPORT_CACHE_SIZE; i++) {
            if (!s->import_cache[i].in_use)
               evict_import_slot(s, &s->import_cache[i]);
         }
         result = aluminos_nvk_compositor_bind(s->device, &s->compositor, &texture, &p->descriptor);
      }
   }
   if (result != VK_SUCCESS) {
      destroy_publication_view(s, p);
      free(p);
      return result;
   }
   if (foreign && p->alias_bo) {
      const struct anv_bo *src_bo = source->bindings[ANV_IMAGE_MEMORY_BINDING_MAIN].address.bo;
      uint32_t gem_handle = src_bo ? src_bo->gem_handle : 0;
      if (gem_handle) {
         struct anv_import_cache *victim = NULL;
         for (unsigned i = 0; i < ANV_IMPORT_CACHE_SIZE; i++) {
            unsigned idx = (s->import_cache_next + i) % ANV_IMPORT_CACHE_SIZE;
            if (!s->import_cache[idx].in_use) {
               victim = &s->import_cache[idx];
               s->import_cache_next = (idx + 1) % ANV_IMPORT_CACHE_SIZE;
               break;
            }
         }
         if (victim) {
            evict_import_slot(s, victim);
            victim->source_image = image->image;
            victim->source_bo = src_bo;
            victim->source_gem_handle = gem_handle;
            victim->width = image->width;
            victim->height = image->height;
            victim->format = image->format;
            victim->opaque = opaque;
            victim->in_use = true;
            victim->alias_image = p->alias_image;
            victim->alias_bo = p->alias_bo;
            victim->view = p->view;
            victim->descriptor = p->descriptor;
            p->cached = victim;
         }
      }
   }
   p->session = s;
   p->image = *image;
   *out = p;
   return VK_SUCCESS;
}

void
aluminos_anv_session_attach_application(struct aluminos_anv_session *s,
                                       struct aluminos_anv_owner *owner,
                                       aluminos_anv_import_read_fn retain)
{
   s->application_owner = owner;
   s->retain_application = retain;
}

VkResult
aluminos_anv_session_import(struct aluminos_anv_session *s, const struct aluminos_nvk_published_image *image,
                            struct anv_publication **out)
{
   aluminos_anv_import_read_fn retain = NULL;
   if (s && s->application_owner && image && image->image) {
      const struct vk_device *device = anv_image_from_handle(image->image)->vk.base.device;
      if (device && device != vk_device_from_handle(s->device) &&
          device->dispatch_table.GetDeviceProcAddr == vk_device_from_handle(s->device)->dispatch_table.GetDeviceProcAddr) {
         const struct anv_device *src = container_of(device, struct anv_device, vk);
         if (src->physical->instance->native_owner == s->application_owner)
            retain = s->retain_application;
      }
   }
   return aluminos_anv_session_import_read(s, image, retain, out);
}

VkResult
aluminos_anv_session_release(struct aluminos_anv_session *s, struct anv_publication *p)
{
   if (!p || p->session != s) return VK_ERROR_INITIALIZATION_FAILED;
   if (p->cached) {
      p->cached->in_use = false;
   } else {
      VkResult result = aluminos_nvk_compositor_unbind(s->device, &s->compositor, p->descriptor);
      if (result != VK_SUCCESS) return result;
      destroy_publication_view(s, p);
   }
   p->image.release(p->image.owner);
   free(p);
   return VK_SUCCESS;
}

struct desktop_texture {
   struct aluminos_nvk_texture texture;
   VkDescriptorSet descriptor;
};

void aluminos_anv_desktop_texture_release(struct aluminos_anv_session *s, struct desktop_texture *t)
{
   if (t->descriptor)
      aluminos_nvk_compositor_unbind(s->device, &s->compositor, t->descriptor);
   aluminos_nvk_texture_destroy(s->device, &t->texture);
   free(t);
}

struct desktop_draw {
   uint32_t x, y, width, height, source_x, source_y, source_width, source_height;
   float color[4];
   const void *pixels;
   size_t bytes, stride;
   uint32_t format, shared_texture;
   struct anv_publication *publication;
   struct desktop_texture *texture;
   uint64_t layer;
   uint32_t opacity;
};

uint64_t aluminos_anv_session_output_address(struct aluminos_anv_session *s,unsigned slot)
{
   if (slot/2>=s->output_count || !s->outputs[slot/2].frames[slot%2].buffer) return 0;
   struct anv_buffer *buffer=anv_buffer_from_handle(s->outputs[slot/2].frames[slot%2].buffer);
   return intel_48b_address(anv_address_physical(buffer->address));
}

static VkResult submit_image_copy_rects(struct aluminos_anv_session *s, VkImage image, VkExtent2D extent,
   VkBuffer destination, const struct aluminos_nvk_rect *rects, uint32_t rect_count)
{
   VkDevice device=s->device;
   struct vk_device_dispatch_table *vk=&vk_device_from_handle(device)->dispatch_table;
   VkCommandBuffer cmd=s->command;
   VkBufferImageCopy stack_regions[64];
   VkBufferImageCopy *regions = rect_count <= 64 ? stack_regions : calloc(rect_count, sizeof(*regions));
   if (!regions) return VK_ERROR_OUT_OF_HOST_MEMORY;
   for (uint32_t i = 0; i < rect_count; i++) {
      const struct aluminos_nvk_rect *rc = &rects[i];
      regions[i] = (VkBufferImageCopy){
         .bufferOffset = ((VkDeviceSize)rc->y * extent.width + rc->x) * 4,
         .bufferRowLength = extent.width,
         .imageOffset = {(int32_t)rc->x, (int32_t)rc->y, 0},
         .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
         .imageExtent = {rc->width, rc->height, 1},
      };
   }
   vk->CmdCopyImageToBuffer(cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, destination, rect_count, regions);
   if (regions != stack_regions) free(regions);
   VkMemoryBarrier barrier = {.sType=VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask=VK_ACCESS_HOST_READ_BIT};
   vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                          0, 1, &barrier, 0, NULL, 0, NULL);
   VkResult result=vk->EndCommandBuffer(cmd);
   if(result!=VK_SUCCESS)return result;
   result=vk->ResetFences(device,1,&s->fence);
   if(result!=VK_SUCCESS)return result;
   VkSubmitInfo submit = {.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount=1, .pCommandBuffers=&cmd};
   result=vk->QueueSubmit(s->queue,1,&submit,s->fence);
   if(result!=VK_SUCCESS)return result;
   result = vk->WaitForFences(device, 1, &s->fence, VK_TRUE, UINT64_C(2000000000));
   /* An unretired submission still owns its resources. The runtime quarantines
    * the session on failure and never presents or submits another frame. */
   return result;
}

VkResult
aluminos_anv_session_draw(struct aluminos_anv_session *s, struct desktop_draw *scene,
                          uint32_t count, uint32_t slot, const uint8_t **output, size_t capacity,
                          const struct aluminos_nvk_rect *rects, uint32_t rect_count, uint64_t *uploaded)
{
   *uploaded = 0;
   if (slot/2 >= s->output_count) return VK_ERROR_INITIALIZATION_FAILED;
   const struct aluminos_nvk_target *target = &s->outputs[slot/2].target;
   const size_t bytes = (size_t)target->width * target->height * 4;
   if (!rect_count || !rects) return VK_ERROR_INITIALIZATION_FAILED;
   for (uint32_t i = 0; i < rect_count; i++) {
      if (!rects[i].width || !rects[i].height || rects[i].x >= target->width || rects[i].y >= target->height ||
          rects[i].width > target->width - rects[i].x || rects[i].height > target->height - rects[i].y)
         return VK_ERROR_INITIALIZATION_FAILED;
   }
   if (!target->image || !s->outputs[slot/2].frames[slot%2].buffer || !output || capacity != bytes || !s->fence || !count || !scene)
      return VK_ERROR_INITIALIZATION_FAILED;
   struct aluminos_nvk_draw *draws = calloc(count, sizeof(*draws));
   VkDevice device = s->device;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   VkResult result = VK_ERROR_OUT_OF_HOST_MEMORY;
   if (!draws) goto done;
#define TRY(call) do { result = (call); if (result != VK_SUCCESS) { \
   fprintf(stderr, "ANV desktop %s returned %d\n", #call, result); goto done; } } while (0)
   VkCommandBuffer cmd = s->command;
   TRY(vk->ResetCommandBuffer(cmd, 0));
   VkCommandBufferBeginInfo begin = {.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags=VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
   TRY(vk->BeginCommandBuffer(cmd, &begin));
   for (uint32_t i = 0; i < count; i++) {
      struct desktop_draw *d = &scene[i];
      draws[i] = (struct aluminos_nvk_draw){.x=d->x, .y=d->y, .width=d->width,
         .height=d->height, .source_x=d->source_x, .source_y=d->source_y,
         .source_width=d->source_width, .source_height=d->source_height, .layer=d->layer, .opacity=d->opacity};
      memcpy(draws[i].color, d->color, sizeof(d->color));
      if (d->publication) {
         const struct anv_publication *p = d->publication;
         if (p->session != s || d->pixels) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
         draws[i].source_width = p->image.width;
         draws[i].source_height = p->image.height;
         draws[i].texture = p->descriptor;
         continue;
      }
      if (d->shared_texture) {
         if (d->shared_texture > i || !scene[d->shared_texture - 1].texture) {
            result = VK_ERROR_INITIALIZATION_FAILED;
            goto done;
         }
         d->texture = scene[d->shared_texture - 1].texture;
      }
      if (d->texture) {
         draws[i].texture = d->texture->descriptor;
         continue;
      }
      if (!d->pixels) continue;
      d->texture = calloc(1, sizeof(*d->texture));
      if (!d->texture) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto done; }
      TRY(aluminos_nvk_texture_create(device, &s->memory, d->source_width, d->source_height,
                                      d->format, &d->texture->texture));
      struct aluminos_nvk_texture_rect rect = {0, 0, d->source_width, d->source_height};
      uint64_t copied;
      TRY(aluminos_nvk_texture_upload(device, cmd, &d->texture->texture, d->pixels,
                                      d->bytes, d->stride, &rect, 1, &copied));
      *uploaded += copied;
      TRY(aluminos_nvk_compositor_bind(device, &s->compositor, &d->texture->texture, &d->texture->descriptor));
      draws[i].texture = d->texture->descriptor;
   }
   TRY(aluminos_nvk_compositor_record_groups_rects(device, cmd, &s->memory, &s->compositor, target, draws, count, rects, rect_count));
   result=submit_image_copy_rects(s,target->image,(VkExtent2D){target->width,target->height},s->outputs[slot/2].frames[slot%2].buffer,rects,rect_count);
   if(result!=VK_SUCCESS){free(draws);return result;}
   *output = s->outputs[slot/2].frames[slot%2].mapped;
done:
   if (result != VK_SUCCESS) {
      for (uint32_t i = 0; i < count; i++) {
         if (scene[i].pixels && scene[i].texture) {
            aluminos_anv_desktop_texture_release(s, scene[i].texture);
            scene[i].texture = NULL;
         }
      }
   }
   free(draws);
   return result;
#undef TRY
}

extern VkResult aluminos_anv_application_create(const VkInstanceCreateInfo *,const VkAllocationCallbacks *,VkInstance *);
extern VkResult aluminos_anv_flip_image(const void *,uint64_t,uint32_t,uint32_t,uint32_t,bool,bool);
extern VkResult aluminos_anv_scanout_image(const void *,uint64_t,uint32_t,uint32_t);

PFN_vkVoidFunction aluminos_anv_application_proc(VkInstance instance,const char *name)
{
   if (!name) return NULL;
   if (!strcmp(name,"vkGetInstanceProcAddr")) return (PFN_vkVoidFunction)aluminos_anv_application_proc;
   if (!strcmp(name,"vkCreateInstance")) return (PFN_vkVoidFunction)aluminos_anv_application_create;
   return native_instance_proc(anv_GetInstanceProcAddr,instance,name);
}

struct anv_present_job {
   struct anv_present_job *next, *image_next;
   VkImage image;
   struct anv_presenter *owner;
   VkFence fence;
   uint64_t address, receipt;
   uint32_t pitch, width, height;
   bool queued, superseded;
};

struct anv_output {
   const void *scanout;
   mtx_t mutex;
   struct u_cnd_monotonic changed;
   thrd_t worker;
   struct anv_present_job *pending,*tail,*active;
   struct anv_presenter *current;
   uint64_t current_receipt;
   bool stopping, lost;
};

struct anv_presenter {
   VkDevice device;
   VkQueue queue;
   struct anv_output *output;
   struct anv_present_job *images;
   bool immediate, mailbox, rgbx;
   uint64_t submitted, retired_count, presented;
};

/* Retire any superseded Mailbox jobs whose render fence has already signaled.
 * Caller holds o->mutex. Never touches o->current (still scanning out on OLED). */
static bool drain_superseded_locked(struct anv_presenter *p)
{
   struct anv_output *o = p->output;
   if (o->lost) return false;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(p->device)->dispatch_table;
   bool retired_any = false;
   for (struct anv_present_job *j = p->images; j; j = j->image_next) {
      if (!j->superseded) continue;
      VkResult fr = vk->GetFenceStatus(p->device, j->fence);
      if (fr == VK_NOT_READY) continue;
      if (fr != VK_SUCCESS || aluminos_anv_scanout_image(o->scanout, j->address, 3, 0) != VK_SUCCESS) {
         o->lost = true;
         u_cnd_monotonic_broadcast(&o->changed);
         return false;
      }
      j->superseded = false;
      j->queued = false;
      p->retired_count++;
      if (j->receipt > p->presented) p->presented = j->receipt;
      retired_any = true;
   }
   if (retired_any) u_cnd_monotonic_broadcast(&o->changed);
   return retired_any;
}

static bool is_receipt_retired_locked(struct anv_presenter *p, uint64_t receipt)
{
   struct anv_output *o = p->output;
   if (receipt > p->submitted) return false;
   if (o->current == p && o->current_receipt == receipt) return false;
   if (o->active && o->active->owner == p && o->active->receipt == receipt) return false;
   for (struct anv_present_job *j = p->images; j; j = j->image_next) {
      if (j->queued && j->receipt == receipt) return false;
   }
   return true;
}

static int output_worker(void *context)
{
   struct anv_output *o=context;
   mtx_lock(&o->mutex);
   while (!o->stopping && !o->lost) {
      struct anv_present_job *job=o->pending;
      if (!job) {
         if (u_cnd_monotonic_wait(&o->changed,&o->mutex)!=thrd_success) o->lost=true;
         continue;
      }
      o->pending=job->next;
      if (!o->pending) o->tail=NULL;
      job->next=NULL;
      o->active=job;
      mtx_unlock(&o->mutex);
      struct anv_presenter *p=job->owner;
      VkDevice device=p->device;
      const char *stage="wait-fence";
      VkResult r=VK_TIMEOUT;
      for (unsigned attempt=0; attempt<10; attempt++) {
         r=vk_device_from_handle(device)->dispatch_table.WaitForFences(
            device,1,&job->fence,VK_TRUE,UINT64_C(2000000000));
         if (r!=VK_TIMEOUT) break;
         mtx_lock(&o->mutex);
         bool stop=o->stopping || o->lost;
         mtx_unlock(&o->mutex);
         if (stop) break;
      }
      if (r==VK_SUCCESS) {
         stage="flip-image";
         r=aluminos_anv_flip_image(o->scanout,job->address,job->pitch,job->width,job->height,p->rgbx,p->immediate);
      }
      mtx_lock(&o->mutex);
      o->active=NULL;
      if (r==VK_SUCCESS) {
         if (o->current) o->current->retired_count++;
         o->current=p;
         o->current_receipt=job->receipt;
         if (job->receipt > p->presented) p->presented=job->receipt;
         job->queued=false;
         drain_superseded_locked(p);
      } else {
         fprintf(stderr,"AluminOS: anv-output-lost stage=%s r=%d\n",stage,(int)r);
         o->lost=true;
      }
      u_cnd_monotonic_broadcast(&o->changed);
   }
   u_cnd_monotonic_broadcast(&o->changed);
   mtx_unlock(&o->mutex);
   return 0;
}

void *aluminos_anv_output_create(const void *scanout)
{
   struct anv_output *o=calloc(1,sizeof(*o));
   if (!o) return NULL;
   o->scanout=scanout;
   if (mtx_init(&o->mutex,mtx_plain)!=thrd_success) goto fail_mutex;
   if (u_cnd_monotonic_init(&o->changed)!=thrd_success) goto fail_condition;
   if (thrd_create(&o->worker,output_worker,o)!=thrd_success) goto fail_thread;
   return o;
fail_thread:
   u_cnd_monotonic_destroy(&o->changed);
fail_condition:
   mtx_destroy(&o->mutex);
fail_mutex:
   free(o);
   return NULL;
}

void aluminos_anv_output_destroy(void *context)
{
   struct anv_output *o=context;
   mtx_lock(&o->mutex);
   o->stopping=true;
   u_cnd_monotonic_broadcast(&o->changed);
   mtx_unlock(&o->mutex);
   thrd_join(o->worker,NULL);
   if (o->current) {
      aluminos_anv_flip_image(o->scanout,0,0,0,0,false,false);
      o->current=NULL;
   }
   o->pending=NULL;
   o->tail=NULL;
   o->active=NULL;
   u_cnd_monotonic_destroy(&o->changed);
   mtx_destroy(&o->mutex);
   free(o);
}

static VkResult submit_present(struct anv_presenter *p,struct anv_present_job *job,VkQueue queue,VkImage image,uint64_t *receipt)
{
   struct anv_output *o = p->output;
   if(o->lost || p->submitted==UINT64_MAX)return VK_ERROR_DEVICE_LOST;
   if(queue!=p->queue)return VK_ERROR_INITIALIZATION_FAILED;
   struct vk_device_dispatch_table *vk=&vk_device_from_handle(p->device)->dispatch_table;
   const struct anv_image *allocation=anv_image_from_handle(image);
   const struct anv_surface *surface=&allocation->planes[0].primary_surface;
   const struct anv_address address=allocation->bindings[surface->memory_range.binding].address;
   VkResult result=vk->ResetFences(p->device,1,&job->fence);
   VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   if (result==VK_SUCCESS) result=vk->QueueSubmit(queue,1,&submit,job->fence);
   if (result!=VK_SUCCESS) {o->lost=true;return result;}
   job->address=intel_48b_address(anv_address_physical(address));
   if (aluminos_anv_scanout_image(o->scanout,job->address,2,0)!=VK_SUCCESS) {
      o->lost=true;
      return VK_ERROR_DEVICE_LOST;
   }
   job->receipt=++p->submitted;
   job->queued=true;
   job->superseded=false;
   job->next=NULL;
   if (p->mailbox) {
      /* Replace any older unflipped pending frame from the same presenter so
       * uncapped rendering runs beyond panel refresh even when eDP Panel Replay
       * scans out synchronously at 120 Hz. */
      struct anv_present_job **link = &o->pending;
      struct anv_present_job *prev = NULL;
      while (*link) {
         struct anv_present_job *cur = *link;
         if (cur->owner == p) {
            *link = cur->next;
            if (o->tail == cur) o->tail = prev;
            cur->next = NULL;
            cur->superseded = true;
         } else {
            prev = cur;
            link = &cur->next;
         }
      }
      drain_superseded_locked(p);
      if (o->lost) return VK_ERROR_DEVICE_LOST;
   }
   if (o->tail) o->tail->next=job;
   else o->pending=job;
   o->tail=job;
   *receipt=job->receipt;
   return VK_SUCCESS;
}

static VkResult present_image(void *ctx,VkQueue queue,VkImage image,uint64_t *receipt)
{
   struct anv_presenter *p=ctx;
   struct anv_output *o=p->output;
   mtx_lock(&o->mutex);
   drain_superseded_locked(p);
   struct anv_present_job *job=p->images;
   while (job && job->image!=image) job=job->image_next;
   VkResult r=!job || job->queued ? VK_ERROR_INITIALIZATION_FAILED :
      submit_present(p,job,queue,image,receipt);
   u_cnd_monotonic_broadcast(&o->changed);
   mtx_unlock(&o->mutex);
   return r;
}

static VkResult present_progress(void *ctx,uint64_t receipt,uint64_t timeout,bool presentation)
{
   struct anv_presenter *p=ctx;
   struct anv_output *o=p->output;
   mtx_lock(&o->mutex);
   drain_superseded_locked(p);
   bool done = presentation ? (receipt <= p->presented) : is_receipt_retired_locked(p, receipt);
   if (!o->lost && !done && timeout) {
      if (!presentation && p->mailbox) {
         /* If another image was superseded and only waiting on its GPU render fence,
          * wait briefly for that fence so AcquireNextImageKHR can reclaim it immediately
          * without blocking on the next display vblank. */
         VkFence sup_fence = VK_NULL_HANDLE;
         for (struct anv_present_job *j = p->images; j; j = j->image_next) {
            if (j->superseded) { sup_fence = j->fence; break; }
         }
         if (sup_fence) {
            uint64_t slice = MIN2(timeout, UINT64_C(2000000));
            mtx_unlock(&o->mutex);
            vk_device_from_handle(p->device)->dispatch_table.WaitForFences(
               p->device, 1, &sup_fence, VK_TRUE, slice);
            mtx_lock(&o->mutex);
            bool woke = drain_superseded_locked(p);
            done = is_receipt_retired_locked(p, receipt);
            if (o->lost || done || woke) {
               VkResult r = o->lost ? VK_ERROR_DEVICE_LOST : done ? VK_SUCCESS : VK_NOT_READY;
               mtx_unlock(&o->mutex);
               return r;
            }
         }
      }
      struct timespec deadline;
      timespec_from_nsec(&deadline,os_time_get_absolute_timeout(MIN2(timeout,UINT64_C(2000000000))));
      while (!o->lost && !done) {
         int r=u_cnd_monotonic_timedwait(&o->changed,&o->mutex,&deadline);
         drain_superseded_locked(p);
         done = presentation ? (receipt <= p->presented) : is_receipt_retired_locked(p, receipt);
         if (r==thrd_timedout) break;
         if (r!=thrd_success) o->lost=true;
      }
   }
   VkResult r=o->lost ? VK_ERROR_DEVICE_LOST : done ? VK_SUCCESS : VK_NOT_READY;
   mtx_unlock(&o->mutex);
   return r;
}

static VkResult present_wait(void *ctx,uint64_t receipt,uint64_t timeout)
{return present_progress(ctx,receipt,timeout,false);}
static VkResult present_wait_display(void *ctx,uint64_t receipt,uint64_t timeout)
{return present_progress(ctx,receipt,timeout,true);}
static VkResult present_poll(void *ctx,uint64_t receipt)
{
   return present_wait(ctx,receipt,0);
}
static VkResult present_disconnect(void *ctx)
{
   struct anv_presenter *p=ctx;
   if(present_poll(p,p->submitted)!=VK_SUCCESS)return VK_ERROR_DEVICE_LOST;
   if (p->images || p->presented != p->submitted || p->retired_count != p->submitted) return VK_ERROR_DEVICE_LOST;
   fprintf(stderr,"AluminOS: WSI direct-scanout submitted=%llu retired=%llu image-copies=0 teardown=verified\n",
      (unsigned long long)p->submitted,(unsigned long long)p->retired_count);
   free(p);
   return VK_SUCCESS;
}
static VkResult create_tiled_image(struct anv_device *device, const VkImageCreateInfo *info,
                                   struct anv_image **out)
{
   struct anv_image *allocation=vk_object_zalloc(&device->vk,NULL,sizeof(*allocation),VK_OBJECT_TYPE_IMAGE);
   if (!allocation) return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct anv_image_create_info create={.vk_info=info,.isl_tiling_flags=ISL_TILING_4_BIT,
      .isl_extra_usage_flags=ISL_SURF_USAGE_DISPLAY_BIT};
   VkResult r=anv_image_init(device,allocation,&create);
   if (r!=VK_SUCCESS) {
      vk_object_free(&device->vk,NULL,allocation);
      return r;
   }
   VkImage handle=anv_image_to_handle(allocation);
   const struct anv_image_plane *plane=&allocation->planes[0];
   if (plane->primary_surface.isl.tiling!=ISL_TILING_4 || plane->aux_usage!=ISL_AUX_USAGE_NONE ||
       plane->primary_surface.memory_range.offset || plane->primary_surface.isl.row_pitch_B<(uint64_t)info->extent.width*4 ||
       plane->primary_surface.isl.row_pitch_B%128 || plane->primary_surface.isl.row_pitch_B/128>0xfff) {
      anv_DestroyImage(anv_device_to_handle(device),handle,NULL);
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   }
   *out = allocation;
   return VK_SUCCESS;
}

static VkResult create_present_image(void *ctx,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct anv_presenter *p = ctx;
   struct anv_device *device = anv_device_from_handle(p->device);
   struct anv_image *allocation;
   VkResult r = create_tiled_image(device, info, &allocation);
   if (r != VK_SUCCESS) return r;
   VkImage handle = anv_image_to_handle(allocation);
   const struct anv_image_plane *plane = &allocation->planes[0];
   r=aluminos_wsi_bind_image_memory(p->device,handle,false,memory);
   if (r==VK_SUCCESS) {
      const struct anv_image_binding *binding=&allocation->bindings[plane->primary_surface.memory_range.binding];
      struct anv_present_job *job=calloc(1,sizeof(*job));
      VkFenceCreateInfo fence={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
      r=job ? device->vk.dispatch_table.CreateFence(p->device,&fence,NULL,&job->fence) : VK_ERROR_OUT_OF_HOST_MEMORY;
      if (r==VK_SUCCESS)
         r=aluminos_anv_scanout_image(p->output->scanout,intel_48b_address(anv_address_physical(binding->address)),1,plane->primary_surface.isl.row_pitch_B);
      if (r!=VK_SUCCESS) {
         if (job && job->fence) device->vk.dispatch_table.DestroyFence(p->device,job->fence,NULL);
         free(job);
         aluminos_nvk_swapchain_image_destroy(p->device,handle,*memory);
         *memory=VK_NULL_HANDLE;
         return r;
      }
      job->pitch=plane->primary_surface.isl.row_pitch_B;
      job->width=info->extent.width;
      job->height=info->extent.height;
      job->owner=p;
      job->image=handle;
      job->image_next=p->images;
      p->images=job;
      *image=handle;
   } else anv_DestroyImage(p->device,handle,NULL);
   return r;
}

static void destroy_present_image(void *ctx,VkImage image,VkDeviceMemory memory)
{
   struct anv_presenter *p=ctx;
   struct anv_image *allocation=anv_image_from_handle(image);
   const struct anv_surface *surface=&allocation->planes[0].primary_surface;
   const struct anv_address address=allocation->bindings[surface->memory_range.binding].address;
   if (aluminos_anv_scanout_image(p->output->scanout,intel_48b_address(anv_address_physical(address)),0,0)!=VK_SUCCESS) {
      vk_device_set_lost(vk_device_from_handle(p->device),"Intel scanout GGTT retirement failed");
      return;
   }
   struct anv_present_job **link=&p->images;
   while (*link && (*link)->image!=image) link=&(*link)->image_next;
   assert(*link && !(*link)->queued);
   struct anv_present_job *job=*link;
   *link=job->image_next;
   vk_device_from_handle(p->device)->dispatch_table.DestroyFence(p->device,job->fence,NULL);
   free(job);
   aluminos_nvk_swapchain_image_destroy(p->device,image,memory);
}

static VkResult retire_present_images(void *ctx)
{
   struct anv_presenter *p=ctx;
   struct anv_output *o=p->output;
   struct timespec deadline;
   timespec_from_nsec(&deadline,os_time_get_absolute_timeout(UINT64_C(10000000000)));
   mtx_lock(&o->mutex);
   while ((o->pending || o->active) && !o->lost) {
      if (u_cnd_monotonic_timedwait(&o->changed,&o->mutex,&deadline)!=thrd_success && (o->pending || o->active))
         o->lost=true;
   }
   while (!o->lost) {
      drain_superseded_locked(p);
      VkFence pending_sup = VK_NULL_HANDLE;
      for (struct anv_present_job *j = p->images; j; j = j->image_next) {
         if (j->superseded) { pending_sup = j->fence; break; }
      }
      if (!pending_sup) break;
      mtx_unlock(&o->mutex);
      VkResult fr = vk_device_from_handle(p->device)->dispatch_table.WaitForFences(
         p->device, 1, &pending_sup, VK_TRUE, UINT64_C(2000000000));
      mtx_lock(&o->mutex);
      if (fr != VK_SUCCESS) { o->lost = true; break; }
   }
   if (!o->lost && o->current==p) {
      if (aluminos_anv_flip_image(o->scanout,0,0,0,0,false,false)!=VK_SUCCESS) o->lost=true;
      else {
         p->retired_count++;
         o->current=NULL;
         o->current_receipt=0;
      }
   }
   u_cnd_monotonic_broadcast(&o->changed);
   VkResult result=o->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
   mtx_unlock(&o->mutex);
   return result;
}
VkResult aluminos_anv_wsi_presenter(const void *scanout,VkDevice device,uint32_t index,const VkSwapchainCreateInfoKHR *info,
                                    struct aluminos_wsi_consumer *out)
{
   if(!scanout || index)return VK_ERROR_FORMAT_NOT_SUPPORTED;
   bool rgbx=false;
   switch (info->imageFormat) {
   case VK_FORMAT_B8G8R8A8_UNORM:
   case VK_FORMAT_B8G8R8A8_SRGB:
      rgbx=false;
      break;
   case VK_FORMAT_R8G8B8A8_UNORM:
   case VK_FORMAT_R8G8B8A8_SRGB:
      rgbx=true;
      break;
   default:
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   }
   struct anv_presenter *p=calloc(1,sizeof(*p));
   if(!p)return VK_ERROR_OUT_OF_HOST_MEMORY;
   p->output=(struct anv_output *)scanout;
   p->immediate=info->presentMode==VK_PRESENT_MODE_IMMEDIATE_KHR;
   p->mailbox=info->presentMode==VK_PRESENT_MODE_IMMEDIATE_KHR ||
              info->presentMode==VK_PRESENT_MODE_MAILBOX_KHR;
   p->rgbx=rgbx;
   p->device=device;
   struct vk_device *dev=vk_device_from_handle(device);
   dev->dispatch_table.GetDeviceQueue(device,0,0,&p->queue);
   if (!p->queue) { free(p);return VK_ERROR_INITIALIZATION_FAILED; }
   *out=(struct aluminos_wsi_consumer){.context=p,.submit=present_image,.poll=present_poll,.disconnect=present_disconnect,.wait_retired=present_wait,.wait_presented=present_wait_display,
      .create_image=create_present_image,.destroy_image=destroy_present_image,.prepare_destroy=retire_present_images};
   return VK_SUCCESS;
}

#include "anv_native_window_present.c"

VkResult aluminos_anv_session_restore_queue(struct aluminos_anv_session *session)
{
   struct anv_device *device = anv_device_from_handle(session->device);
   for (unsigned i = 0; i < device->queue_count; i++)
      if (device->queues[i].family->engine_class == INTEL_ENGINE_CLASS_RENDER)
         return device->info->verx10 == 300
            ? gfx30_aluminos_restore_render_queue(&device->queues[i])
            : gfx125_aluminos_restore_render_queue(&device->queues[i]);
   return VK_ERROR_INITIALIZATION_FAILED;
}
