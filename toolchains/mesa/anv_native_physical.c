/* SPDX-License-Identifier: MIT */
/* Included in the adapted physical-device implementation to retain Mesa's
 * compiler, ISL, VA layout and property calculations without DRM discovery. */

VkResult
aluminos_anv_enumerate(struct vk_instance *base)
{
   struct anv_instance *instance = container_of(base, struct anv_instance, vk);
   if (!instance->native_owner || instance->native_info.kmd_type != INTEL_KMD_TYPE_ALUMINOS ||
       instance->native_info.verx10 != 125)
      return VK_ERROR_INCOMPATIBLE_DRIVER;
   struct anv_physical_device *device = vk_zalloc(&base->alloc, sizeof(*device), 8,
                                                 VK_SYSTEM_ALLOCATION_SCOPE_INSTANCE);
   if (!device) return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct vk_physical_device_dispatch_table dispatch;
   vk_physical_device_dispatch_table_from_entrypoints(&dispatch, &anv_physical_device_entrypoints, true);
   VkResult result = vk_physical_device_init(&device->vk, base, NULL, NULL, NULL, &dispatch);
   if (result != VK_SUCCESS) goto fail_alloc;
   device->instance = instance;
   device->info = instance->native_info;
   device->local_fd = device->master_fd = -1;
   result = anv_physical_device_init_drirc(device);
   if (result != VK_SUCCESS) goto fail_base;
   device->gtt_size = device->info.gtt_size;
   device->page_size = 4096;
   device->uses_relocs = false;
   /* Native PPGTT holes are not mapped to a shared scratch page. */
   device->has_scratch_page = false;
   device->indirect_descriptors = !intel_has_extended_bindless(&device->info) ||
                                  device->drirc.debug.force_indirect_descriptors;
   device->rt_change_needs_flush = true;
   device->always_flush_cache = device->drirc.debug.always_flush_cache;
   device->info.no_jay = device->drirc.perf.disable_jay;
   device->has_astc_ldr = isl_format_supports_sampling(&device->info, ISL_FORMAT_ASTC_LDR_2D_4X4_FLT16);
   /* The qualified owner exposes coherent WB system RAM with PAT[3]. */
   device->sys.region = &device->info.mem.sram.mem;
   device->sys.size = device->info.mem.sram.mappable.size;
   device->sys.available = device->info.mem.sram.mappable.free;
   device->memory.heap_count = 1;
   device->memory.heaps[0] = (struct anv_memory_heap){
      .size = device->sys.size, .flags = VK_MEMORY_HEAP_DEVICE_LOCAL_BIT,
   };
   device->memory.type_count = 2;
   device->memory.types[0] = (struct anv_memory_type){
      .propertyFlags = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                       VK_MEMORY_PROPERTY_HOST_COHERENT_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
      .heapIndex = 0,
   };
   device->memory.types[1] = device->memory.types[0];
   device->memory.types[1].dynamic_visible = true;
   device->memory.default_buffer_mem_types = 1;
   device->memory.dynamic_visible_mem_types = 2;
   device->memory.heaps_budget = calloc(1, sizeof(*device->memory.heaps_budget));
   if (!device->memory.heaps_budget) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto fail_drirc; }
   /* This CPU sync implementation is shared with the native NVK runtime. Its
    * ordinary wait/signal path contains no NVIDIA device operations. */
   device->sync_types[0] = &aluminos_nvk_sync_type;
   device->vk.supported_sync_types = device->sync_types;
   device->vk.pipeline_cache_import_ops = anv_cache_import_ops;
   device->info.has_ray_tracing = false;
   device->info.has_userptr_uapi = false;
   device->info.has_mmap_offset = false;
   device->sparse_type = ANV_SPARSE_TYPE_NOT_SUPPORTED;
   device->has_protected_contexts = false;
   device->has_reg_timestamp = false;
   device->can_get_vm_faults = false;
   device->brw_disable_subgroup_size_control =
      !intel_use_jay_for_stage(&device->info, MESA_SHADER_COMPUTE) &&
      device->drirc.debug.disable_subgroup_size_control;
   device->queue.family_count = 1;
   device->queue.families[0] = (struct anv_queue_family){
      .queueFlags = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT,
      .queueCount = 1, .engine_class = INTEL_ENGINE_CLASS_RENDER,
   };
   if (instance->native_vcs_ready) {
      device->queue.families[device->queue.family_count++] = (struct anv_queue_family){
         .queueFlags = VK_QUEUE_VIDEO_DECODE_BIT_KHR, .queueCount = 1,
         .engine_class = INTEL_ENGINE_CLASS_VIDEO,
      };
   }
   device->compiler = brw_compiler_create(NULL, &device->info);
   if (!device->compiler) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto fail_budget; }
   device->compiler->shader_debug_log = compiler_debug_log;
   device->compiler->shader_perf_log = compiler_perf_log;
   device->compiler->spilling_rate = device->drirc.debug.shader_spilling_rate;
   device->compiler->limit_trig_input_range = device->drirc.debug.limit_trig_input_range;
   isl_device_init(&device->isl_dev, &device->info);
   device->isl_dev.buffer_length_in_aux_addr = !intel_needs_workaround(&device->info, 14019708328);
   device->isl_dev.sampler_route_to_lsc = device->drirc.debug.sampler_route_to_lsc;
   device->isl_dev.l1_storage_wt = device->drirc.debug.storage_l1_wt;
   device->isl_dev.requires_padding = true;
   anv_physical_device_init_va_ranges(device);
   result = anv_physical_device_init_uuids(device);
   if (result != VK_SUCCESS) goto fail_compiler;
   get_device_extensions(device, &device->vk.supported_extensions);
   /* Mask Linux KMD / DRM / external-FD / unimplemented native extensions. */
   device->vk.supported_extensions.KHR_external_fence_fd = false;
   device->vk.supported_extensions.KHR_external_memory_fd = false;
   device->vk.supported_extensions.KHR_external_semaphore_fd = false;
   device->vk.supported_extensions.EXT_external_memory_dma_buf = false;
   device->vk.supported_extensions.EXT_external_memory_host = false;
   device->vk.supported_extensions.EXT_image_drm_format_modifier = false;
   device->vk.supported_extensions.EXT_map_memory_placed = false;
   device->vk.supported_extensions.EXT_memory_budget = false;
   device->vk.supported_extensions.EXT_pci_bus_info = false;
   device->vk.supported_extensions.EXT_physical_device_drm = false;
   device->vk.supported_extensions.EXT_queue_family_foreign = false;
   device->vk.supported_extensions.KHR_performance_query = false;
   device->vk.supported_extensions.INTEL_performance_query = false;
   device->vk.supported_extensions.KHR_device_fault = false;
   device->vk.supported_extensions.EXT_device_fault = false;
   device->vk.supported_extensions.KHR_calibrated_timestamps = false;
   device->vk.supported_extensions.EXT_calibrated_timestamps = false;
   device->vk.supported_extensions.KHR_video_encode_queue = false;
   device->vk.supported_extensions.KHR_video_encode_h264 = false;
   device->vk.supported_extensions.KHR_video_encode_h265 = false;
   device->vk.supported_extensions.KHR_video_decode_h265 = false;
   device->vk.supported_extensions.KHR_video_decode_av1 = false;
   device->vk.supported_extensions.KHR_video_decode_vp9 = false;
   device->vk.supported_extensions.KHR_video_maintenance1 = false;
   device->vk.supported_extensions.KHR_video_maintenance2 = false;
   device->vk.supported_extensions.KHR_present_id = false;
   device->vk.supported_extensions.KHR_present_id2 = false;
   device->vk.supported_extensions.KHR_present_wait = false;
   device->vk.supported_extensions.KHR_present_wait2 = false;
   device->vk.supported_extensions.KHR_present_mode_fifo_latest_ready = false;
   device->vk.supported_extensions.EXT_present_mode_fifo_latest_ready = false;
   device->vk.supported_extensions.EXT_present_timing = false;
   device->vk.supported_extensions.KHR_swapchain_maintenance1 = false;
   device->vk.supported_extensions.EXT_swapchain_maintenance1 = false;
   device->vk.supported_extensions.KHR_swapchain_mutable_format = false;
   device->vk.supported_extensions.KHR_display_swapchain = false;
   device->vk.supported_extensions.EXT_display_control = false;
   device->vk.supported_extensions.EXT_full_screen_exclusive = false;
   device->vk.supported_extensions.EXT_hdr_metadata = false;
   device->vk.supported_extensions.GOOGLE_display_timing = false;
   device->vk.supported_extensions.KHR_video_queue = instance->native_vcs_ready;
   device->vk.supported_extensions.KHR_video_decode_queue = instance->native_vcs_ready;
   device->vk.supported_extensions.KHR_video_decode_h264 = instance->native_vcs_ready;
   device->vk.supported_extensions.KHR_swapchain = true;
   device->vk.supported_extensions.KHR_incremental_present = true;
   get_features(device, &device->vk.supported_features);
   device->vk.supported_features.samplerYcbcrConversion = instance->native_vcs_ready;
   device->vk.supported_features.memoryMapPlaced = false;
   device->vk.supported_features.memoryUnmapReserve = false;
   device->vk.supported_features.performanceCounterQueryPools = false;
   device->vk.supported_features.videoMaintenance1 = false;
   device->vk.supported_features.videoMaintenance2 = false;
   device->vk.supported_features.videoDecodeVP9 = false;
   device->vk.supported_features.presentId = false;
   device->vk.supported_features.presentId2 = false;
   device->vk.supported_features.presentWait = false;
   device->vk.supported_features.presentWait2 = false;
   device->vk.supported_features.swapchainMaintenance1 = false;
   device->vk.supported_features.presentModeFifoLatestReady = false;
   /* Expose Vulkan 1.3 for native applications, DXVK, and VKD3D-Proton. */
   get_properties(device, &device->vk.properties);
   device->vk.properties.apiVersion = VK_API_VERSION_1_3;
   gfx125_init_physical_device_state(device);
   gfx125_init_instructions(device);
   list_addtail(&device->vk.link, &base->physical_devices.list);
   return VK_SUCCESS;
fail_compiler:
   ralloc_free(device->compiler);
fail_budget:
   free(device->memory.heaps_budget);
fail_drirc:
   anv_physical_device_finish_drirc(device);
fail_base:
   vk_physical_device_finish(&device->vk);
fail_alloc:
   vk_free(&base->alloc, device);
   return result;
}

void
anv_physical_device_destroy(struct vk_physical_device *base)
{
   struct anv_physical_device *device = container_of(base, struct anv_physical_device, vk);
   ralloc_free(device->compiler);
   free(device->memory.heaps_budget);
   anv_physical_device_finish_drirc(device);
   vk_physical_device_finish(base);
   vk_free(&device->instance->vk.alloc, device);
}
