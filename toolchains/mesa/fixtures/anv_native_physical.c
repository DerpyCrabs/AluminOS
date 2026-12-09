/* SPDX-License-Identifier: MIT */
/* Execute the real factory with allocation/runtime/compiler API doubles.
 * Compilation against the actual pinned Mesa headers is a separate build gate. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
typedef int VkResult;
enum { VK_SUCCESS, VK_ERROR_INCOMPATIBLE_DRIVER, VK_ERROR_OUT_OF_HOST_MEMORY,
       VK_SYSTEM_ALLOCATION_SCOPE_INSTANCE, INTEL_KMD_TYPE_ALUMINOS,
       ISL_FORMAT_ASTC_LDR_2D_4X4_FLT16, VK_API_VERSION_1_1, VK_API_VERSION_1_3,
       ANV_SPARSE_TYPE_NOT_SUPPORTED };
enum { VK_MEMORY_HEAP_DEVICE_LOCAL_BIT = 1, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT = 1,
       VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT = 2, VK_MEMORY_PROPERTY_HOST_COHERENT_BIT = 4,
       VK_MEMORY_PROPERTY_HOST_CACHED_BIT = 8, VK_QUEUE_GRAPHICS_BIT = 1,
       VK_QUEUE_COMPUTE_BIT = 2, VK_QUEUE_TRANSFER_BIT = 4, VK_QUEUE_VIDEO_DECODE_BIT_KHR = 32, INTEL_ENGINE_CLASS_VIDEO = 2, INTEL_ENGINE_CLASS_RENDER = 0 };
#define container_of(ptr, type, member) ((type *)((char *)(ptr) - offsetof(type, member)))
struct list_head { struct list_head *next, *prev; };
static void list_addtail(struct list_head *node, struct list_head *head)
{ node->prev = head->prev; node->next = head; head->prev->next = node; head->prev = node; }
struct vk_instance { int alloc; struct {const char *app_name;} app_info; struct {struct list_head list;} physical_devices; };
struct intel_device_info {
   int kmd_type, ver, verx10; uint64_t gtt_size; bool no_jay, has_ray_tracing, has_userptr_uapi, has_mmap_offset,
        has_aux_map, has_systolic;
   struct {struct {int mem; struct {uint64_t size, free;} mappable;} sram;} mem;
};
struct anv_instance { struct vk_instance vk; void *native_owner; struct intel_device_info native_info; bool native_vcs_ready; };
struct vk_properties { unsigned apiVersion; };
struct vk_sync_type { int unused; };
struct vk_features {
   bool deviceGeneratedCommands;
   bool dynamicGeneratedPipelineLayout;
   bool accelerationStructureCaptureReplay;
   bool rayTracingPipelineShaderGroupHandleCaptureReplay;
   bool globalPriorityQuery;
   bool imageCompressionControlSwapchain;
   bool videoEncodeAV1;
   bool presentTiming;
   bool presentAtAbsoluteTime;
   bool presentAtRelativeTime;
   bool synchronization2, timelineSemaphore, samplerYcbcrConversion, independentBlend,
        sampleRateShading, multiDrawIndirect, fillModeNonSolid, samplerAnisotropy,
        shaderStorageImageExtendedFormats, shaderInt8, shaderFloat16, subgroupSizeControl,
        computeFullSubgroups, memoryMapPlaced, memoryUnmapReserve, performanceCounterQueryPools,
        videoMaintenance1, videoMaintenance2, videoDecodeVP9,
        presentId, presentId2, presentWait, presentWait2, swapchainMaintenance1,
        presentModeFifoLatestReady;
};
struct vk_device_extension_table {
   bool EXT_device_generated_commands;
   bool EXT_external_memory_acquire_unmodified;
   bool KHR_global_priority;
   bool EXT_global_priority;
   bool EXT_global_priority_query;
   bool EXT_image_compression_control_swapchain;
   bool KHR_video_encode_av1;
   bool KHR_incremental_present, KHR_swapchain, KHR_video_queue, KHR_video_decode_queue, KHR_video_decode_h264,
        KHR_video_encode_queue, KHR_video_encode_h264, KHR_video_encode_h265,
        KHR_video_decode_h265, KHR_video_decode_av1, KHR_video_decode_vp9,
        KHR_video_maintenance1, KHR_video_maintenance2,
        KHR_present_id, KHR_present_id2, KHR_present_wait, KHR_present_wait2,
        KHR_present_mode_fifo_latest_ready, EXT_present_mode_fifo_latest_ready, EXT_present_timing,
        KHR_swapchain_maintenance1, EXT_swapchain_maintenance1, KHR_swapchain_mutable_format,
        KHR_display_swapchain, EXT_display_control, EXT_full_screen_exclusive, EXT_hdr_metadata,
        GOOGLE_display_timing,
        KHR_synchronization2, KHR_timeline_semaphore, KHR_shader_float16_int8, EXT_subgroup_size_control,
        KHR_external_fence_fd, KHR_external_memory_fd, KHR_external_semaphore_fd,
        EXT_external_memory_dma_buf, EXT_external_memory_host, EXT_image_drm_format_modifier,
        EXT_map_memory_placed, EXT_memory_budget, EXT_pci_bus_info, EXT_physical_device_drm,
        EXT_queue_family_foreign, KHR_performance_query, INTEL_performance_query,
        KHR_device_fault, EXT_device_fault, KHR_calibrated_timestamps, EXT_calibrated_timestamps;
};
struct vk_physical_device {
   struct list_head link; const struct vk_sync_type **supported_sync_types;
   const void *pipeline_cache_import_ops; struct vk_properties properties;
   struct vk_features supported_features;
   struct vk_device_extension_table supported_extensions;
   void *disk_cache;
};
struct vk_physical_device_dispatch_table { int initialized; };
struct anv_memory_heap { uint64_t size; unsigned flags; };
struct anv_memory_type { unsigned propertyFlags, heapIndex; bool dynamic_visible; };
struct anv_queue_family { unsigned queueFlags, queueCount, engine_class; };
struct compiler { void (*shader_debug_log)(void), (*shader_perf_log)(void); unsigned spilling_rate; bool limit_trig_input_range; };
struct isl_device { bool buffer_length_in_aux_addr, sampler_route_to_lsc, l1_storage_wt, requires_padding; };
struct anv_physical_device {
   struct vk_physical_device vk; struct anv_instance *instance; struct intel_device_info info;
   int local_fd, master_fd, sparse_type; uint64_t gtt_size, page_size;
   bool brw_disable_subgroup_size_control, uses_relocs, has_scratch_page, alloc_aux_tt_mem,
        has_cooperative_matrix, has_compression_control, expose_compression_control, indirect_descriptors,
        rt_change_needs_flush, always_flush_cache, has_astc_ldr, has_protected_contexts,
        has_reg_timestamp, can_get_vm_faults;
   struct {struct {bool force_indirect_descriptors, always_flush_cache, limit_trig_input_range,
                        sampler_route_to_lsc, storage_l1_wt, no_16bit, disable_subgroup_size_control,
                        force_filter_addr_rounding; unsigned shader_spilling_rate; int force_vk_vendor;} debug;
           struct {bool disable_jay, promote_cbv_push_buffer;} perf;
           struct {bool compression_control_enabled, fully_covered;} features;} drirc;
   struct {const int *region; uint64_t size, available;} sys;
   struct {unsigned heap_count, type_count, default_buffer_mem_types, dynamic_visible_mem_types;
           struct anv_memory_heap heaps[1]; struct anv_memory_type types[6]; int *heaps_budget;} memory;
   const struct vk_sync_type *sync_types[2];
   struct {unsigned family_count; struct anv_queue_family families[2];} queue;
   struct compiler *compiler; struct isl_device isl_dev;
};
static const int anv_physical_device_entrypoints;
static const void *anv_cache_import_ops = &anv_physical_device_entrypoints;
static const struct vk_sync_type aluminos_nvk_sync_type;
static unsigned failure, allocations, live, bases, drircs, layouts, properties, generations;
static void *test_calloc(size_t count, size_t size)
{
   allocations++;
   if ((failure == 1 && allocations == 1) || (failure == 4 && allocations == 2) ||
       (failure == 5 && allocations == 3)) return NULL;
   void *p = calloc(count, size); assert(p); live++; return p;
}
static void test_free(void *p) { if (p) { assert(live); live--; free(p); } }
static void *vk_zalloc(void *alloc, size_t size, unsigned align, unsigned scope)
{ (void)alloc; assert(align == 8 && scope == VK_SYSTEM_ALLOCATION_SCOPE_INSTANCE); return test_calloc(1, size); }
static void vk_free(void *alloc, void *p) { (void)alloc; test_free(p); }
static void vk_physical_device_dispatch_table_from_entrypoints(struct vk_physical_device_dispatch_table *d,
                                                               const void *entry, bool overwrite)
{ assert(entry && overwrite); d->initialized = 1; }
static VkResult vk_physical_device_init(struct vk_physical_device *d, struct vk_instance *i,
                                       void *a, void *b, void *c, struct vk_physical_device_dispatch_table *table)
{ (void)d; (void)i; assert(!a && !b && !c && table->initialized); if (failure == 2) return -1; bases++; return VK_SUCCESS; }
static void vk_physical_device_finish(struct vk_physical_device *d) { (void)d; assert(bases); bases--; }
static VkResult anv_physical_device_init_drirc(struct anv_physical_device *d)
{ (void)d; if (failure == 3) return -1; drircs++; return VK_SUCCESS; }
static void anv_physical_device_finish_drirc(struct anv_physical_device *d) { (void)d; assert(drircs); drircs--; }
enum { MESA_SHADER_COMPUTE };
static bool intel_use_jay_for_stage(const struct intel_device_info *i, int stage)
{ assert(stage == MESA_SHADER_COMPUTE); return !i->no_jay; }
static bool intel_has_extended_bindless(const struct intel_device_info *i) { (void)i; return true; }
static bool isl_format_supports_sampling(const struct intel_device_info *i, int f)
{ (void)i; assert(f == ISL_FORMAT_ASTC_LDR_2D_4X4_FLT16); return false; }
static struct compiler *brw_compiler_create(void *parent, const struct intel_device_info *i)
{ assert(!parent && i->kmd_type == INTEL_KMD_TYPE_ALUMINOS); return test_calloc(1, sizeof(struct compiler)); }
static void compiler_debug_log(void) {}
static void compiler_perf_log(void) {}
static void ralloc_free(void *p) { test_free(p); }
static void isl_device_init(struct isl_device *d, const struct intel_device_info *i) { (void)d; assert(i->verx10 == 125); }
static bool intel_needs_workaround(const struct intel_device_info *i, uint64_t id) { (void)i; assert(id == 14019708328); return true; }
static void anv_physical_device_init_va_ranges(struct anv_physical_device *d)
{ assert(d->gtt_size == (1ull << 48) && d->page_size == 4096); layouts++; }
static VkResult anv_physical_device_init_uuids(struct anv_physical_device *d)
{ (void)d; return failure == 6 ? -1 : VK_SUCCESS; }
static void anv_physical_device_init_disk_cache(struct anv_physical_device *d)
{ (void)d; }
static void disk_cache_destroy(void *c) { (void)c; }
static void get_device_extensions(const struct anv_physical_device *d, struct vk_device_extension_table *ext)
{
   assert(d->compiler && layouts);
   *ext = (struct vk_device_extension_table){
      .EXT_device_generated_commands = true,
      .EXT_external_memory_acquire_unmodified = true,
      .KHR_global_priority = true,
      .EXT_global_priority = true,
      .EXT_global_priority_query = true,
      .EXT_image_compression_control_swapchain = true,
      .KHR_video_encode_av1 = true,
      .KHR_synchronization2 = true, .KHR_timeline_semaphore = true,
      .KHR_shader_float16_int8 = !d->drirc.debug.no_16bit,
      .EXT_subgroup_size_control = !d->brw_disable_subgroup_size_control,
      .KHR_external_memory_fd = true, .EXT_external_memory_dma_buf = true,
      .EXT_memory_budget = true, .EXT_physical_device_drm = true,
      .INTEL_performance_query = true, .KHR_video_encode_h264 = true,
      .KHR_present_wait = true, .EXT_swapchain_maintenance1 = true,
   };
}
static void get_features(const struct anv_physical_device *d, struct vk_features *f)
{
   assert(d->compiler && layouts);
   *f = (struct vk_features){
      .deviceGeneratedCommands = true,
      .dynamicGeneratedPipelineLayout = true,
      .accelerationStructureCaptureReplay = true,
      .rayTracingPipelineShaderGroupHandleCaptureReplay = true,
      .globalPriorityQuery = true,
      .imageCompressionControlSwapchain = true,
      .videoEncodeAV1 = true,
      .presentTiming = true,
      .presentAtAbsoluteTime = true,
      .presentAtRelativeTime = true,
      .synchronization2 = true, .timelineSemaphore = true, .samplerYcbcrConversion = true,
      .independentBlend = true, .sampleRateShading = true, .multiDrawIndirect = true,
      .fillModeNonSolid = true, .samplerAnisotropy = true, .shaderStorageImageExtendedFormats = true,
      .shaderInt8 = true, .shaderFloat16 = !d->drirc.debug.no_16bit,
      .subgroupSizeControl = !d->brw_disable_subgroup_size_control,
      .computeFullSubgroups = !d->brw_disable_subgroup_size_control,
      .memoryMapPlaced = true, .performanceCounterQueryPools = true, .videoMaintenance1 = true,
      .presentWait = true, .swapchainMaintenance1 = true,
   };
}
static void get_properties(const struct anv_physical_device *d, struct vk_properties *p)
{ assert(d->compiler && layouts); p->apiVersion = 999; properties++; }
static void gfx125_init_physical_device_state(struct anv_physical_device *d) { (void)d; generations++; }
static void gfx125_init_instructions(struct anv_physical_device *d) { (void)d; generations++; }
static void gfx30_init_physical_device_state(struct anv_physical_device *d) { (void)d; generations++; }
static void gfx30_init_instructions(struct anv_physical_device *d) { (void)d; generations++; }
#define VKAPI_ATTR
#define VKAPI_CALL
enum { VK_INCOMPLETE = 5, VK_DEVICE_GROUP_PRESENT_MODE_LOCAL_BIT_KHR = 1 };
typedef struct vk_physical_device *VkPhysicalDevice;
struct fixture_device { VkPhysicalDevice physical; };
typedef struct fixture_device *VkDevice;
typedef unsigned VkSurfaceKHR;
typedef unsigned VkDeviceGroupPresentModeFlagsKHR;
typedef struct { unsigned presentMask[32], modes; } VkDeviceGroupPresentCapabilitiesKHR;
typedef struct { unsigned width, height; } VkExtent2D;
typedef struct { VkExtent2D currentExtent; } VkSurfaceCapabilitiesKHR;
typedef struct { struct { int x, y; } offset; VkExtent2D extent; } VkRect2D;
#define vk_device_from_handle(device) (device)
#define vk_physical_device_to_handle(physical) (physical)
static VkResult anv_GetPhysicalDeviceSurfaceCapabilitiesKHR(VkPhysicalDevice physical, VkSurfaceKHR surface,
                                                             VkSurfaceCapabilitiesKHR *caps)
{
   assert(physical);
   if (surface != 1) return -1;
   caps->currentExtent = (VkExtent2D){1280, 720};
   return VK_SUCCESS;
}
enum {
   VK_STRUCTURE_TYPE_SURFACE_CAPABILITIES_PRESENT_ID_2_KHR = 1000479000,
   VK_STRUCTURE_TYPE_SURFACE_CAPABILITIES_PRESENT_WAIT_2_KHR = 1000480000,
   VK_STRUCTURE_TYPE_SHARED_PRESENT_SURFACE_CAPABILITIES_KHR = 1000111000,
   VK_STRUCTURE_TYPE_SURFACE_FORMAT_2_KHR = 1000119002,
};
typedef struct VkBaseOutStructure { int sType; struct VkBaseOutStructure *pNext; } VkBaseOutStructure;
typedef struct { int sType; void *pNext; VkSurfaceKHR surface; } VkPhysicalDeviceSurfaceInfo2KHR;
typedef struct { int sType; void *pNext; VkSurfaceCapabilitiesKHR surfaceCapabilities; } VkSurfaceCapabilities2KHR;
typedef struct { int sType; void *pNext; unsigned presentId2Supported; } VkSurfaceCapabilitiesPresentId2KHR;
typedef struct { int sType; void *pNext; unsigned presentWait2Supported; } VkSurfaceCapabilitiesPresentWait2KHR;
typedef struct { int sType; void *pNext; unsigned sharedPresentSupportedUsageFlags; } VkSharedPresentSurfaceCapabilitiesKHR;
typedef struct { unsigned format, colorSpace; } VkSurfaceFormatKHR;
typedef struct { int sType; void *pNext; VkSurfaceFormatKHR surfaceFormat; } VkSurfaceFormat2KHR;
static VkResult anv_GetPhysicalDeviceSurfaceFormatsKHR(VkPhysicalDevice physical, VkSurfaceKHR surface,
                                                       uint32_t *count, VkSurfaceFormatKHR *formats)
{
   assert(physical);
   if (surface != 1) return -1;
   static const VkSurfaceFormatKHR supported[] = {{10, 20}, {11, 21}};
   if (!formats) { *count = 2; return VK_SUCCESS; }
   if (*count > 2) *count = 2;
   memcpy(formats, supported, *count * sizeof(*formats));
   return *count < 2 ? VK_INCOMPLETE : VK_SUCCESS;
}
#define calloc(count, size) test_calloc(count, size)
#define free(pointer) test_free(pointer)
#include "../anv_native_physical.c"
#undef calloc
#undef free
static void test_surface_queries2(VkPhysicalDevice physical)
{
   VkPhysicalDeviceSurfaceInfo2KHR info = {.surface = 1};
   VkSharedPresentSurfaceCapabilitiesKHR shared = {VK_STRUCTURE_TYPE_SHARED_PRESENT_SURFACE_CAPABILITIES_KHR, NULL, 7};
   VkBaseOutStructure unknown = {-1, (VkBaseOutStructure *)&shared};
   VkSurfaceCapabilitiesPresentId2KHR id = {VK_STRUCTURE_TYPE_SURFACE_CAPABILITIES_PRESENT_ID_2_KHR, &unknown, 1};
   VkSurfaceCapabilitiesPresentWait2KHR wait = {VK_STRUCTURE_TYPE_SURFACE_CAPABILITIES_PRESENT_WAIT_2_KHR, &id, 1};
   VkSurfaceCapabilities2KHR caps = {.pNext = &wait};
   assert(anv_GetPhysicalDeviceSurfaceCapabilities2KHR(physical, &info, &caps) == VK_SUCCESS);
   assert(caps.surfaceCapabilities.currentExtent.width == 1280 && caps.surfaceCapabilities.currentExtent.height == 720);
   assert(!wait.presentWait2Supported && !id.presentId2Supported && !shared.sharedPresentSupportedUsageFlags);
   assert(caps.pNext == &wait && wait.pNext == &id && id.pNext == &unknown);
   assert(unknown.sType == -1 && unknown.pNext == (VkBaseOutStructure *)&shared);

   uint32_t count = 0;
   VkSurfaceFormat2KHR formats[3] = {{.pNext = &unknown}, {.pNext = &id}, {0}};
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, formats) == VK_INCOMPLETE && !count);
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, NULL) == VK_SUCCESS && count == 2);
   count = 1;
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, formats) == VK_INCOMPLETE && count == 1);
   assert(formats[0].surfaceFormat.format == 10 && formats[0].surfaceFormat.colorSpace == 20 && !formats[1].sType);
   count = 3;
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, formats) == VK_SUCCESS && count == 2);
   assert(formats[0].sType == VK_STRUCTURE_TYPE_SURFACE_FORMAT_2_KHR && formats[1].sType == formats[0].sType);
   assert(formats[1].surfaceFormat.format == 11 && formats[1].surfaceFormat.colorSpace == 21);
   assert(formats[0].pNext == &unknown && formats[1].pNext == &id && !formats[2].sType);

   info.surface = 0;
   assert(anv_GetPhysicalDeviceSurfaceCapabilities2KHR(physical, &info, &caps) == -1);
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, NULL) == -1);
   assert(anv_GetPhysicalDeviceSurfaceFormats2KHR(physical, &info, &count, formats) == -1);
}

int main(void)
{
   for (failure = 0; failure <= 10; failure++) {
      allocations = live = bases = drircs = layouts = properties = generations = 0;
      struct anv_instance instance = {.native_owner = &failure, .native_info = {
         .kmd_type = INTEL_KMD_TYPE_ALUMINOS, .ver = 12, .verx10 = 125, .gtt_size = 1ull << 48,
         .has_aux_map = true, .has_systolic = true,
         .mem.sram.mappable = {.size = 1ull << 30, .free = 1ull << 29},
      }};
      instance.native_vcs_ready = failure == 10;
      if (failure == 10) instance.vk.app_info.app_name = "Cyberpunk2077.exe";
      struct list_head *head = &instance.vk.physical_devices.list;
      head->next = head->prev = head;
      if (failure == 7) instance.native_owner = NULL;
      if (failure == 8) instance.native_info.kmd_type = -1;
      if (failure == 9) instance.native_info.verx10 = 200;
      VkResult result = aluminos_anv_enumerate(&instance.vk);
      if (failure && failure != 10) {
         assert(result != VK_SUCCESS && head->next == head && head->prev == head);
         assert(!live && !bases && !drircs && !properties && !generations);
         if (failure >= 7) assert(!allocations);
         continue;
      }
      assert(result == VK_SUCCESS && live == 3 && bases == 1 && drircs == 1 && generations == 2);
      struct anv_physical_device *d = container_of(head->next, struct anv_physical_device, vk.link);
      assert(head->next == head->prev && d->instance == &instance && d->local_fd == -1 && d->master_fd == -1);
      assert(d->memory.heap_count == 1 && d->memory.heaps[0].size == (1ull << 30));
      assert(d->memory.type_count == 6 && d->memory.types[0].propertyFlags == 1);
      assert(d->memory.types[1].propertyFlags == 7 && d->memory.types[2].propertyFlags == 15);
      assert(!d->memory.types[0].dynamic_visible && d->memory.types[3].dynamic_visible);
      assert(d->memory.default_buffer_mem_types == 0x7 && d->memory.dynamic_visible_mem_types == 0x38);
      assert(d->vk.supported_extensions.KHR_swapchain);
      assert(d->vk.supported_extensions.KHR_incremental_present);
      assert(d->vk.supported_extensions.KHR_swapchain_mutable_format);
      assert(d->vk.supported_extensions.EXT_memory_budget);
      d->sys.available = 0;
      aluminos_anv_update_meminfo(d);
      assert(d->sys.available == (2ull << 20));
      d->sys.available = d->sys.size * 2;
      aluminos_anv_update_meminfo(d);
      assert(d->sys.available == d->sys.size);
      assert(d->vk.supported_features.shaderFloat16 && d->vk.supported_features.computeFullSubgroups);
      assert(d->vk.supported_features.shaderStorageImageExtendedFormats && d->vk.supported_features.multiDrawIndirect);
      assert(d->queue.family_count == (instance.native_vcs_ready ? 2u : 1u) && d->queue.families[0].queueCount == 1 && d->queue.families[0].queueFlags == 7);
      if (instance.native_vcs_ready) {
         assert(d->queue.families[1].queueFlags == VK_QUEUE_VIDEO_DECODE_BIT_KHR);
         assert(d->queue.families[1].engine_class == INTEL_ENGINE_CLASS_VIDEO);
      }
      assert(d->vk.supported_sync_types[0] == &aluminos_nvk_sync_type && !d->vk.supported_sync_types[1]);
      assert(d->vk.supported_extensions.KHR_video_decode_h264 == instance.native_vcs_ready);
      assert(!d->vk.supported_extensions.KHR_external_memory_fd);
      assert(!d->vk.supported_extensions.EXT_physical_device_drm && !d->vk.supported_extensions.INTEL_performance_query);
      assert(d->vk.supported_extensions.KHR_present_id && d->vk.supported_extensions.KHR_present_wait && !d->vk.supported_extensions.EXT_swapchain_maintenance1);
      assert(d->vk.supported_features.samplerYcbcrConversion == instance.native_vcs_ready);
      assert(!d->vk.supported_features.memoryMapPlaced && !d->vk.supported_features.performanceCounterQueryPools);
      assert(d->vk.supported_features.presentId && d->vk.supported_features.presentWait && !d->vk.supported_features.swapchainMaintenance1);
      assert(!d->vk.supported_extensions.EXT_device_generated_commands);
      assert(!d->vk.supported_extensions.EXT_external_memory_acquire_unmodified);
      assert(!d->vk.supported_extensions.KHR_global_priority);
      assert(!d->vk.supported_extensions.EXT_global_priority);
      assert(!d->vk.supported_extensions.EXT_global_priority_query);
      assert(!d->vk.supported_extensions.EXT_image_compression_control_swapchain);
      assert(!d->vk.supported_extensions.KHR_video_encode_av1);
      assert(!d->vk.supported_features.deviceGeneratedCommands);
      assert(!d->vk.supported_features.dynamicGeneratedPipelineLayout);
      assert(!d->vk.supported_features.accelerationStructureCaptureReplay);
      assert(!d->vk.supported_features.rayTracingPipelineShaderGroupHandleCaptureReplay);
      assert(!d->vk.supported_features.globalPriorityQuery);
      assert(!d->vk.supported_features.imageCompressionControlSwapchain);
      assert(!d->vk.supported_features.videoEncodeAV1);
      assert(!d->vk.supported_features.presentTiming);
      assert(!d->vk.supported_features.presentAtAbsoluteTime);
      assert(!d->vk.supported_features.presentAtRelativeTime);
      assert(d->vk.properties.apiVersion == VK_API_VERSION_1_3);
      assert(!d->uses_relocs && !d->rt_change_needs_flush && !d->isl_dev.requires_padding && d->has_scratch_page);
      assert(d->alloc_aux_tt_mem && d->has_cooperative_matrix && d->has_compression_control && d->expose_compression_control);
      assert(d->drirc.perf.promote_cbv_push_buffer && d->drirc.debug.force_filter_addr_rounding);
      assert(d->drirc.features.compression_control_enabled && d->drirc.features.fully_covered);
      assert(d->drirc.debug.force_vk_vendor == (instance.vk.app_info.app_name ? -1 : 0));
      test_surface_queries2(&d->vk);
      struct fixture_device device = { &d->vk };
      VkDeviceGroupPresentCapabilitiesKHR caps;
      memset(&caps, 0xff, sizeof(caps));
      assert(anv_GetDeviceGroupPresentCapabilitiesKHR(&device, &caps) == VK_SUCCESS);
      assert(caps.presentMask[0] == 1 && caps.modes == VK_DEVICE_GROUP_PRESENT_MODE_LOCAL_BIT_KHR);
      for (unsigned i = 1; i < 32; ++i) assert(!caps.presentMask[i]);
      VkDeviceGroupPresentModeFlagsKHR modes = 0;
      assert(anv_GetDeviceGroupSurfacePresentModesKHR(&device, 1, &modes) == VK_SUCCESS);
      assert(modes == VK_DEVICE_GROUP_PRESENT_MODE_LOCAL_BIT_KHR);
      assert(anv_GetDeviceGroupSurfacePresentModesKHR(&device, 0, &modes) == -1);
      uint32_t count = 0;
      VkRect2D rect;
      assert(anv_GetPhysicalDevicePresentRectanglesKHR(&d->vk, 1, &count, &rect) == VK_INCOMPLETE && !count);
      assert(anv_GetPhysicalDevicePresentRectanglesKHR(&d->vk, 1, &count, NULL) == VK_SUCCESS && count == 1);
      assert(anv_GetPhysicalDevicePresentRectanglesKHR(&d->vk, 1, &count, &rect) == VK_SUCCESS);
      assert(count == 1 && !rect.offset.x && !rect.offset.y && rect.extent.width == 1280 && rect.extent.height == 720);
      assert(anv_GetPhysicalDevicePresentRectanglesKHR(&d->vk, 0, &count, &rect) == -1);
      head->next = head->prev = head; /* Mesa instance unlinks before destroy. */
      anv_physical_device_destroy(&d->vk);
      assert(!live && !bases && !drircs);
   }
   return 0;
}
