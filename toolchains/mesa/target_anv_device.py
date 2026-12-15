"""Native ownership adaptation of the pinned ANV logical-device lifecycle."""
from target_intel_device import replace_once, remove_span


def body(text, start, end, replacement):
    if text.count(start) != 1 or text.count(end) != 1:
        raise ValueError('ANV device function boundary changed')
    first, last = text.index(start), text.index(end)
    opening = text.index('\n{', first)
    if not first < opening < last:
        raise ValueError('ANV device function order changed')
    return text[:opening] + '\n{\n' + replacement + '\n}\n\n' + text[last:]


def adapt_device(text):
    for name in ('drm-uapi/drm.h', 'vk_drm_syncobj.h', 'common/intel_common.h',
                 'i915/anv_device.h', 'xe/anv_device.h'):
        text = replace_once(text, '#include "' + name + '"\n', '')
    text = replace_once(text, '#include <xf86drm.h>\n', '')
    text = replace_once(text, '#include "anv_private.h"',
                        '#include "anv_private.h"\n#include "anv_native.h"\n#include "anv_native_device.h"')
    text = body(text, 'static VkResult\nanv_device_setup_context_or_vm(',
                'static bool\nanv_device_destroy_context_or_vm(',
                '   return aluminos_anv_device_acquire(device, pCreateInfo, num_queues);')
    text = body(text, 'static bool\nanv_device_destroy_context_or_vm(',
                'static VkResult\nanv_device_init_trtt(',
                '   return aluminos_anv_device_release(device);')
    # Public sparse/performance capabilities are unadvertised by the native
    # physical device. Do not create Linux TRTT/OA resources for that device.
    text = remove_span(text, 'static VkResult\nanv_device_init_trtt(',
                       'static void\nanv_device_init_descriptors_view(')
    text = replace_once(text, '   result = anv_device_init_trtt(device);\n   if (result != VK_SUCCESS)\n      goto fail_companion_cmd_pool;\n\n', '')
    text = text.replace('   anv_device_finish_trtt(device);\n', '')
    text = text.replace('   anv_device_perf_init(device);\n', '')
    text = text.replace('   anv_device_perf_finish(device);\n', '')
    text = replace_once(text, '      result = anv_import_ahb_memory(_device, mem);',
                        '      result = VK_ERROR_FEATURE_NOT_PRESENT;')
    # Validate indices/counts before upstream indexes queue.families[].
    text = replace_once(text, '   anv_wait_for_attach();',
                        '   if (!aluminos_anv_device_create_info_valid(pCreateInfo))\n      return VK_ERROR_INITIALIZATION_FAILED;\n   for (unsigned i = 0; i < pCreateInfo->queueCreateInfoCount; ++i)\n      if (pCreateInfo->pQueueCreateInfos[i].queueFamilyIndex >= anv_physical_device_from_handle(physicalDevice)->queue.family_count)\n         return VK_ERROR_INITIALIZATION_FAILED;')
    text = remove_span(text, '   /* XXX(chadv): Can we dup() physicalDevice->fd here? */',
                       '   uint32_t num_queues = 0;')
    text = replace_once(text, '   uint32_t num_queues = 0;',
                        '   device->fd = -1;\n   device->vk.check_status = aluminos_anv_device_check_status;\n'
                        '   device->vk.command_buffer_ops = &anv_cmd_buffer_ops;\n\n   uint32_t num_queues = 0;')
    text = replace_once(text, '   vk_device_dispatch_table_from_entrypoints(&dispatch_table,\n      &wsi_device_entrypoints, false);\n', '')
    text = replace_once(text, '   intel_virtio_unref_fd(device->fd);\n', '')
    text = text.replace('   close(device->fd);\n', '')
    anchor = '   result = anv_device_setup_context_or_vm(device, pCreateInfo, num_queues);'
    text = replace_once(text, anchor,
                        '   if (physical_device->instance->native_worker_access) {\n'
                        '      vk_device_enable_threaded_submit(&device->vk);\n'
                        '   }\n' + anchor)
    # The owner retains the single VM; unlike Linux VM destruction, release
    # does not implicitly remove mappings. Remove the null reservation first.
    anchor = '   anv_device_finish_vma_heaps(device);'
    if text.count(anchor) != 2:
        raise ValueError('ANV VMA destruction paths changed')
    at = text.index(anchor, text.index('void anv_DestroyDevice('))
    text = text[:at] + ('   if (anv_device_bind_null_va(device,\n'
                        '         &device->physical->va.null_initialized_heap, ANV_VM_UNBIND) != VK_SUCCESS)\n'
                        '      aluminos_anv_owner_mark_lost(device->physical->instance->native_owner);\n\n') + text[at:]
    # Calibrated timestamps and external memory are not exposed. In particular
    # an fd is never interpreted as a native allocation capability.
    for start, end in (
        ('VkResult anv_GetMemoryFdKHR(', 'VkResult anv_GetMemoryFdPropertiesKHR('),
        ('VkResult anv_GetMemoryFdPropertiesKHR(', 'VkResult anv_GetMemoryHostPointerPropertiesEXT('),
        ('VkResult anv_GetMemoryHostPointerPropertiesEXT(', 'void anv_FreeMemory('),
    ):
        text = body(text, start, end, '   return VK_ERROR_FEATURE_NOT_PRESENT;')
    text = body(text, 'VkResult anv_GetCalibratedTimestampsKHR(',
                'const struct intel_device_info_pat_entry *\nanv_device_get_pat_entry(',
                '   return VK_ERROR_FEATURE_NOT_PRESENT;')
    text = replace_once(text,
                        '   mem->dedicated_image = image;',
                        '   mem->dedicated_image = image;\n'
                        '   if (image && (image->planes[0].primary_surface.isl.usage & ISL_SURF_USAGE_DISPLAY_BIT))\n'
                        '      alloc_flags |= ANV_BO_ALLOC_SCANOUT;')
    text = replace_once(text,
                        '   } else {\n      /* Required to set some host mode to have a valid pat index set */\n      alloc_flags |= ANV_BO_ALLOC_HOST_COHERENT;\n   }',
                        '   } else {\n      /* Pure DEVICE_LOCAL uses non-coherent PAT[0] WB on AluminOS. */\n   }')
    text = body(text, 'const struct intel_device_info_pat_entry *\nanv_device_get_pat_entry(',
                'struct intel_pagefault_buffer *\nanv_device_alloc_get_vm_faults(',
                '   return (alloc_flags & ANV_BO_ALLOC_SCANOUT) ?\n'
                '      &device->info->pat.scanout :\n'
                '      (alloc_flags & ANV_BO_ALLOC_HOST_CACHED) ?\n'
                '      &device->info->pat.cached_coherent :\n'
                '      (alloc_flags & (ANV_BO_ALLOC_HOST_COHERENT | ANV_BO_ALLOC_MAPPED |\n'
                '                      ANV_BO_ALLOC_DYNAMIC_VISIBLE_POOL)) ?\n'
                '      &device->info->pat.writecombining : &device->info->pat.writeback_incoherent;')
    start = text.index('struct intel_pagefault_buffer *\nanv_device_alloc_get_vm_faults(')
    opening = text.index('\n{', start)
    text = text[:opening] + '\n{\n   return NULL; /* Native faults arrive through the owner status. */\n}\n'
    return text


def adapt_queue(text):
    for name in ('i915/anv_queue.h', 'xe/anv_queue.h'):
        text = replace_once(text, '#include "' + name + '"\n', '')
    text = replace_once(text, '#include "anv_private.h"',
                        '#include "anv_private.h"\n#include "anv_native_device.h"')
    text = body(text, 'static VkResult\nanv_create_engine(',
                'static void\nanv_destroy_engine(',
                '   if (pCreateInfo->queueFamilyIndex >= device->physical->queue.family_count || pCreateInfo->queueCount != 1 || pCreateInfo->flags)\n'
                '      return VK_ERROR_INITIALIZATION_FAILED;\n'
                '   /* Registration belongs to the exclusive native owner. */\n'
                '   return aluminos_anv_device_check_status(&device->vk);')
    text = body(text, 'static void\nanv_destroy_engine(', 'VkResult\nanv_queue_init(',
                '   /* Init submissions are joined by anv_queue_finish before this\n'
                '    * borrowed queue is released. The parent owner retains the RCS\n'
                '    * registration until ordinary system shutdown. */\n'
                '   (void)queue;')
    text = text.replace('&device->physical->sync_syncobj_type,',
                        'device->physical->vk.supported_sync_types[0],')
    return text
