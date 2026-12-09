#!/usr/bin/env python3
"""Build ANV frontend objects with the shared native SDK, excluding Linux KMD."""
import json
import shlex
import struct
import subprocess
from pathlib import Path
from generated import generate_files
from target_nak_c import write_changed, ninja_path
from target_nvk import file_list, nvk_command, native_build_id
from target_intel_device import replace_once, remove_span
from target_anv_device import adapt_device, adapt_queue, body
from target_anv_image import adapt_image_lifecycle, adapt_buffer


def adapt_private(text):
    for header in ('vk_drm_syncobj.h', 'dev/virtio/intel_virtio.h'):
        text = replace_once(text, '#include "' + header + '"\n', '')
    text = replace_once(text, 'struct anv_instance {\n    struct vk_instance                          vk;\n};',
                        'struct aluminos_anv_owner;\nstruct anv_instance {\n    struct vk_instance vk;\n    struct aluminos_anv_owner *native_owner;\n    struct intel_device_info native_info;\n    bool native_vcs_ready;\n    bool native_worker_access;\n};')
    text = replace_once(text, '#include "anv_drirc.h"',
                        '#include "anv_drirc.h"\n#include "anv_native_table.h"')
    anchor = 'struct anv_queue {\n   struct vk_queue                           vk;'
    text = replace_once(text, anchor, anchor + '\n   uint64_t native_retired, native_last_render;')
    start = text.index('struct anv_state_table {')
    end = text.index('\n};', start) + 3
    text = text[:start] + 'struct anv_state_table {\n   struct anv_device *device;\n   struct anv_native_table native;\n};' + text[end:]
    text = replace_once(text, 'static inline struct anv_state *\nanv_state_table_get(',
                        'static inline struct anv_free_entry *\nanv_state_entry(struct anv_state_table *table, uint32_t idx)\n{\n   struct anv_free_entry *entry = anv_native_table_get(&table->native, idx);\n   assert(entry);\n   return entry;\n}\n\nstatic inline struct anv_state *\nanv_state_table_get(')
    text = replace_once(text, 'return &table->map[idx].state;', 'return &anv_state_entry(table, idx)->state;')
    text = remove_span(text, '#define anv_genX(devinfo, thing)', '/* Gen-specific function declarations */')
    text = replace_once(text, '/* Gen-specific function declarations */',
                        '#define anv_genX(devinfo, thing) ({ assert((devinfo)->verx10 == 125 || (devinfo)->verx10 == 300); (devinfo)->verx10 == 300 ? &gfx30_##thing : &gfx125_##thing; })\n\n/* Gen-specific function declarations */')
    return text


def native_address_header(text):
    # Preserve Mesa's actual canonical-address helpers and their license, while
    # not declaring ioctl or fd-based GEM operations in a native frontend.
    start = '#ifdef HAVE_INTEL_VIRTIO\n'
    if text.count(start) != 2:
        raise ValueError('Intel GEM helper boundary changed')
    text = text[:text.index(start)] + '\n#ifdef __cplusplus\n}\n#endif\n#endif\n'
    for header in ('sys/ioctl.h',):
        text = replace_once(text, '#include <' + header + '>\n', '')
    text = replace_once(text, '#include "drm-uapi/drm.h"\n', '')
    return text


def adapt_instance(text):
    text = replace_once(text, '#include "anv_private.h"', '#include "anv_private.h"\n#include "anv_native.h"')
    text = replace_once(text, '   vk_instance_dispatch_table_from_entrypoints(\n      &dispatch_table, &wsi_instance_entrypoints, false);\n', '')
    text = replace_once(text, '   instance->vk.physical_devices.try_create_for_drm = anv_physical_device_try_create;',
                        '   instance->vk.physical_devices.enumerate = aluminos_anv_enumerate;')
    surface = '   .KHR_surface                              = true,\n'
    capabilities2 = '   .KHR_get_surface_capabilities2            = true,\n'
    guard = '#ifdef ANV_USE_WSI_PLATFORM\n'
    text = replace_once(text, guard + capabilities2 + surface, capabilities2 + surface + guard)
    text = replace_once(text, '.EXT_headless_surface                     = true,',
                        '.EXT_headless_surface                     = false,')
    text = replace_once(text, '   vk_instance_finish(&instance->vk);',
                        '   vk_instance_finish(&instance->vk);\n   aluminos_anv_release_instance_owner(instance->native_owner);')
    # Perfetto data-source setup is outside the native offscreen contract.
    text = replace_once(text, '   intel_driver_ds_init();\n', '')
    marker = '/* With version 1+ of the loader interface'
    if text.count(marker) != 1:
        raise ValueError('ANV loader export changed')
    # NVK and ANV coexist in one static OS image; use their prefixed native API.
    return text[:text.index(marker)]


def adapt_queries(text):
    # The native KMD has no OA stream or metrics-library owner. Retain Mesa's
    # regular query allocation, availability, timestamp and occlusion commands.
    start = text.index('   switch (pCreateInfo->queryType)')
    text = text[:start] + """   if (pCreateInfo->queryType != VK_QUERY_TYPE_TIMESTAMP &&
       pCreateInfo->queryType != VK_QUERY_TYPE_OCCLUSION &&
       pCreateInfo->queryType != VK_QUERY_TYPE_RESULT_STATUS_ONLY_KHR &&
       pCreateInfo->queryType != VK_QUERY_TYPE_PIPELINE_STATISTICS)
      return VK_ERROR_FEATURE_NOT_PRESENT;
""" + text[start:]
    for kind in ('KHR', 'INTEL'):
        marker = 'case VK_QUERY_TYPE_PERFORMANCE_QUERY_' + kind + ': {'
        while marker in text:
            start = text.index(marker)
            # Each case ends with a closing brace at its own indentation.
            indent = text[text.rfind('\n', 0, start)+1:start]
            end = text.index('\n' + indent + '}\n', start) + len(indent) + 2
            text = text[:start] + text[end:]
    start = text.index('   if (pool->vk.query_type == VK_QUERY_TYPE_PERFORMANCE_QUERY_INTEL)')
    end = text.index('if (pool->vk.query_type == VK_QUERY_TYPE_VIDEO_ENCODE_FEEDBACK_KHR)', start)
    text = text[:start] + '   ' + text[end:]
    text = remove_span(text, '   if (metrics_library_query_pool)', '   vk_free2')
    start = text.index('   if (pool->vk.query_type == VK_QUERY_TYPE_PERFORMANCE_QUERY_INTEL)',
                       text.index('void genX(DestroyQueryPool)'))
    end = text.index('   ANV_ADDR_BINDING_REPORT_BO_UNBIND', start)
    return text[:start] + text[end:]


def adapt_allocator(text):
    text = remove_span(text, 'struct anv_state_table_cleanup {', 'void\nanv_free_list_push(')
    text = replace_once(text, 'void\nanv_free_list_push(',
                        '#include "anv_native_state.c"\n\nvoid\nanv_free_list_push(')
    text = text.replace('table->map[last].next', 'anv_state_entry(table, last)->next')
    text = text.replace('table->map[current.offset].next', 'anv_state_entry(table, current.offset)->next')
    text = text.replace('&table->map[current.offset]', 'anv_state_entry(table, current.offset)')
    for header in ('util/anon_file.h', 'util/os_mman.h', 'util/futex.h'):
        text = replace_once(text, '#include "' + header + '"\n', '')
    text = replace_once(text, '#include "anv_private.h"',
                        '#include "anv_private.h"\n#include "anv_native.h"\n#include "anv_native_wait.h"')
    # These allocation loops already publish through atomic state words. Keep
    # their protocol, but use the native scheduler and propagate wait failures.
    for word, value, device in (('pool_state->end', 'state.end', 'pool->device'),
                                 ('pool->block.end', 'block.end', 'block_pool->device')):
        text = text.replace('futex_wake(&' + word + ', INT32_MAX);',
                            'if (!anv_native_wake(&' + word + ')) return vk_device_set_lost(&' + device + '->vk, "state pool wake failed");')
        text = replace_once(text, 'futex_wait(&' + word + ', ' + value + ', NULL);',
                            'if (!anv_native_wait(&' + word + ', ' + value + ')) return vk_device_set_lost(&' + device + '->vk, "state pool wait failed");')
    def replace_body(text, start, end, body):
        first, last = text.index(start), text.index(end)
        opening = text.index('\n{', first)
        if not first < opening < last:
            raise ValueError('ANV allocator function boundaries changed')
        return text[:opening] + '\n{\n' + body + '\n}\n\n' + text[last:]
    text = replace_body(text, 'static VkResult\nmap_placed_addr_slab(',
                        'VkResult\nanv_device_map_bo(', '   return VK_ERROR_MEMORY_MAP_FAILED;')
    text = replace_body(text, 'VkResult\nanv_device_unmap_bo(',
                        'VkResult\nanv_device_import_bo_from_host_ptr(',
                        '   return aluminos_anv_unmap_bo(device, bo, map, map_size, replace);')
    names = ['anv_device_import_bo_from_host_ptr', 'anv_device_import_bo',
             'anv_device_export_bo', 'anv_device_get_bo_tiling', 'anv_device_set_bo_tiling']
    for index, name in enumerate(names):
        end = 'VkResult\n' + names[index + 1] + '(' if index + 1 < len(names) else 'void\nanv_device_release_bo('
        text = replace_body(text, 'VkResult\n' + name + '(', end,
                            '   return vk_error(device, VK_ERROR_FEATURE_NOT_PRESENT);')
    # Imported handles use exactly the same VMA binding, BO registry and
    # failure cleanup as freshly created handles.
    alloc = text.index('VkResult\nanv_device_alloc_bo(')
    tail = text.index('   VkResult result = anv_bo_vma_alloc_or_close', alloc)
    end = text.index('\n}', tail)
    shared = text[tail:end]
    helper = ('static VkResult\naluminos_anv_register_bo(struct anv_device *device, '
              'struct anv_bo new_bo, uint64_t explicit_address, uint32_t alignment, '
              'struct anv_bo **bo_out)\n{\n'
              '   enum anv_bo_alloc_flags alloc_flags = new_bo.alloc_flags;\n' + shared + '\n}\n\n')
    text = (text[:alloc] + helper + text[alloc:tail] +
            '   return aluminos_anv_register_bo(device, new_bo, explicit_address, alignment, bo_out);' +
            text[end:] + '\n#include "anv_native_import.c"\n')
    if 'table->map' in text or 'table->fd' in text:
        raise ValueError('unadapted ANV state table access')
    return text


def verify_native_symbols(symbols):
    for line in symbols.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        name, kind = parts[:2]
        if kind in ('U', 'w') and name.startswith(
                ('drm', 'ioctl', 'intel_ioctl', 'vk_drm_', 'anv_i915_', 'anv_xe_',
                 'anv_gem_', 'mmap', 'munmap', 'os_mmap', 'os_create_anonymous_file')):
            raise ValueError('Linux KMD dependency in native ANV: ' + name)
        if kind in ('T', 'W') and name.startswith('vk_icd'):
            raise ValueError('unprefixed ICD export in static ANV: ' + name)


def adapt_physical(text):
    # The pinned ANV table lists the same extension twice with the same value.
    text = replace_once(text,
        '      /* VK_EXT_device_memory_report */\n      .deviceMemoryReport = true,\n\n      /* VK_EXT_graphics_pipeline_library */',
        '      /* VK_EXT_graphics_pipeline_library */')
    for name in ('i915/anv_device.h', 'xe/anv_device.h', 'common/intel_common.h',
                 'common/xe/intel_gem.h', 'common/xe/intel_queue.h'):
        text = replace_once(text, '#include "' + name + '"\n', '')
    text = replace_once(text, '#include <xf86drm.h>\n', '')
    text = replace_once(text, '#include "anv_private.h"',
                        '#include "anv_private.h"\n#include "anv_native.h"\n#include "nvk_native_sync.h"\n#include "anv_native_build_id.h"')
    text = remove_span(text, 'static simple_mtx_t physical_budgets_mutex', 'static void\nanv_drirc_shader_cb(')
    text = remove_span(text, 'static struct anv_memory_budget *\nget_physical_device_budget(',
                       '/* This is probably far to big')
    text = remove_span(text, 'static uint64_t\nanv_restrict_sys_heap_size(',
                       'static VkResult\nanv_physical_device_init_uuids(')
    start = '   blake3_hasher build_id_ctx;'
    end = '   /* Fills device->shader_binary_uuid'
    text = remove_span(text, start, end)
    text = replace_once(text, end, '   memcpy(device->driver_build_sha1, anv_native_build_id, sizeof(device->driver_build_sha1));\n\n' + end)
    text = remove_span(text, 'static void\nanv_override_engine_counts(',
                       'static VkQueueFamilyProperties\nget_anv_queue_family_properties_template(')
    text = replace_once(text, 'static VkQueueFamilyProperties\nget_anv_queue_family_properties_template(',
                        '#include "anv_native_physical.c"\n\nstatic VkQueueFamilyProperties\nget_anv_queue_family_properties_template(')
    text = replace_once(text, '   anv_update_meminfo(device, device->local_fd);',
                        '   /* EXT_memory_budget is not exposed by the native backend. */')
    start = text.index('                  prop->videoCodecOperations = VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR')
    end = text.index('\n               }', start)
    text = text[:start] + '                  prop->videoCodecOperations = VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR;' + text[end:]
    return text


def adapt_cmd_buffer(text):
    return body(text, 'VkResult genX(CmdSetPerformanceStreamMarkerINTEL)(',
                '#define TIMESTAMP 0x2358',
                '   return VK_ERROR_FEATURE_NOT_PRESENT;')


def adapt_init_state(text):
    # Native offscreen currently has no u_trace GPU capture callbacks.
    for field in ('cmd_emit_timestamp', 'cmd_capture_data'):
        text = replace_once(text, '   pdevice->' + field + ' = genX(' + field + ');',
                            '   pdevice->' + field + ' = NULL;')
    text += """
#include "anv_native.h"
VkResult genX(aluminos_restore_render_queue)(struct anv_queue *queue)
{
   return init_render_queue_state(queue, false);
}
"""
    return text


def adapt_formats(text):
    # Do not advertise ray tracing or sparse formats without native submission
    # support. These are feature rejections, not successful no-op operations.
    text = replace_once(text, '      if (isl_mod_info->supports_clear_color && plane_format.isl_format !=\n          blorp_copy_get_color_format(&physical_device->isl_dev,\n                                      plane_format.isl_format)) {',
                        '      if (isl_mod_info->supports_clear_color) {')
    text = remove_span(text, '      if (devinfo->has_ray_tracing) {',
                       '   }\n\n   if (vbo_format')
    text = remove_span(text, '   if (is_sparse) {\n      if (anv_sparse_image_check_support',
                       '   assert(sampleCounts != 0);')
    text = replace_once(text, '   assert(sampleCounts != 0);',
                        '   if (is_sparse) goto unsupported;\n\n   assert(sampleCounts != 0);')
    start = text.index('void anv_GetPhysicalDeviceSparseImageFormatProperties2(')
    opening = text.index('\n{', start)
    end = text.index('void anv_GetPhysicalDeviceExternalBufferProperties(', opening)
    text = text[:opening] + '\n{\n   *pPropertyCount = 0;\n}\n\n' + text[end:]
    return text


def adapt_image(text):
    # ANV owns the per-image CCS backing and AUX-TT mappings. The display
    # plane fetches its color surface directly and has no CCS plane programmed.
    return replace_once(text, '   isl_surf_usage_flags_t isl_usage = isl_extra_usage;',
                        '   isl_surf_usage_flags_t isl_usage = isl_extra_usage;\n'
                        '   if (isl_extra_usage & ISL_SURF_USAGE_DISPLAY_BIT)\n'
                        '      isl_usage |= ISL_SURF_USAGE_DISABLE_AUX_BIT;')


def adapt_batch_sync(text):
    return replace_once(text, '&device->physical->sync_syncobj_type,',
                        'device->physical->vk.supported_sync_types[0],')


def adapt_batch_chain(text):
    text = adapt_batch_sync(text)
    text = body(text, 'VkResult\nanv_queue_submit(', 'void\nanv_cmd_buffer_clflush(',
                '   struct anv_queue *queue = container_of(vk_queue, struct anv_queue, vk);\n'
                '   struct anv_device *device = queue->device;\n'
                '   if (submit->buffer_bind_count || submit->image_opaque_bind_count || submit->image_bind_count)\n'
                '      return VK_ERROR_FEATURE_NOT_PRESENT;\n'
                '   anv_queue_free_initial_submission(queue);\n'
                '   simple_mtx_lock(&device->mutex);\n'
                '   VkResult result = anv_queue_submit_cmd_buffers_locked(queue, submit, NULL);\n'
                '   simple_mtx_unlock(&device->mutex);\n'
                '   return result;')
    text = replace_once(text, '   if (perf_query_pool && device->physical->perf->oag_global_enable)\n      anv_oag_resolve_all_pools(device);',
                        '   if (perf_query_pool) return VK_ERROR_FEATURE_NOT_PRESENT;')
    return text


def verify_shader_callback(symbols):
    # ANV deliberately keeps the compiler callback local and exposes it through
    # vk_device_shader_ops. An undefined reference or a table alone is not proof.
    entries = [line.split() for line in symbols.splitlines()]
    for name, kinds in (('anv_shader_compile', ('t', 'T')),
                        ('anv_device_shader_ops', ('D',))):
        if not any(len(p) >= 4 and p[0] == name and p[1] in kinds and int(p[3], 16) > 0
                   for p in entries):
            raise ValueError('ANV shader compiler implementation absent: ' + name)


def anv_shader_build_id(root):
    # Hash only inputs that can affect compiled ANV shader/pipeline binaries
    # (pinned Mesa version, compiler build rules, and device limits/features),
    # so WSI/swapchain/dispatch or test edits do not invalidate the shader cache.
    import hashlib
    digest = hashlib.sha256()
    for name in (
        'mesa.json',
        'build_target.py',
        'target_anv.py',
        'anv_native.h',
        'anv_native_device.h',
        'anv_native_device.c',
        'anv_native_physical.c',
        'anv_native_kmd.c',
        'anv_native_render.c',
        'intel_native_device.h',
    ):
        path = root / name
        if path.is_file():
            data = path.read_bytes()
            digest.update(name.encode() + b'\0')
            digest.update(len(data).to_bytes(8, 'little'))
            digest.update(data)
    return digest.digest()


def run(work, sdk, env):
    source, build = work / 'target-source', work / 'target-build'
    upstream = source / 'src/intel/vulkan'
    out = work / 'target-anv'
    (out / 'common').mkdir(parents=True, exist_ok=True)
    (out / 'shaders').mkdir(exist_ok=True)
    here = Path(__file__).resolve().parent
    write_changed(out / 'anv_native_build_id.h',
                  ('static const uint8_t anv_native_build_id[] = {' +
                   ','.join(map(str, anv_shader_build_id(here))) + '};\n').encode())
    shader_header = '#include <stdint.h>\n'
    for name in ('triangle.vert', 'triangle.frag'):
        assembly = here / 'fixtures' / (name + '.spvasm')
        spirv = out / (name + '.spv')
        subprocess.run(['spirv-as', '--target-env', 'spv1.0', str(assembly), '-o', str(spirv)], env=env, check=True)
        subprocess.run(['spirv-val', '--target-env', 'vulkan1.0', str(spirv)], env=env, check=True)
        data = spirv.read_bytes()
        words = struct.unpack('<' + 'I' * (len(data) // 4), data)
        shader_header += 'static const uint32_t ' + name.replace('.', '_') + '[] = {' + ','.join(map(str, words)) + '};\n'
    write_changed(out / 'anv_native_triangle.h', shader_header.encode())
    for path in upstream.glob('*.h'):
        text = path.read_text()
        if path.name == 'anv_private.h': text = adapt_private(text)
        write_changed(out / path.name, text.encode())
    write_changed(out / 'common/intel_gem.h', native_address_header(
        (source / 'src/intel/common/intel_gem.h').read_text()).encode())
    write_changed(out / 'anv_instance.c', adapt_instance((upstream / 'anv_instance.c').read_text()).encode())
    for name in ('anv_native.h', 'anv_native_memory.h', 'native_completion_event.h', 'anv_native_table.h', 'anv_native_state.c', 'anv_native_import.c', 'anv_native_wait.h',
                 'anv_native_physical.c', 'anv_native_device.h', 'native_triangle_pixels.h', 'nvk_native_sync.h', 'intel_native_device.h'):
        write_changed(out / name, (here / name).read_bytes())
    xml = source / 'src/vulkan/registry/vk.xml'
    command = ['python3', str(source / 'src/vulkan/util/vk_entrypoints_gen.py'),
               '--xml', str(xml), '--proto', '--weak', '--prefix', 'anv', '--beta', 'false',
               '--out-h', str(out / 'anv_entrypoints.h'), '--out-c', str(out / 'anv_entrypoints.c')]
    for prefix in ('gfx9', 'gfx11', 'gfx12', 'gfx125', 'gfx20', 'gfx30', 'gfx35',
                   'anv_doom64', 'anv_furmark', 'anv_hitman3', 'anv_android', 'anv_rmv'):
        command += ['--device-prefix', prefix]
    generate_files(command, [out / 'anv_entrypoints.h', out / 'anv_entrypoints.c'], env=env)
    generate_files(['python3', str(upstream / 'anv_drirc_gen.py'), '-p', str(source / 'src/util'),
                    '--drirc-src', str(out / 'anv_drirc.c'), '--drirc-hdr', str(out / 'anv_drirc.h'),
                    '--validate', str(upstream / '00-anv-defaults.conf')],
                   [out / 'anv_drirc.c', out / 'anv_drirc.h'], env=env)
    generate_files(['python3', str(source / 'src/util/glsl2spirv.py'),
                    str(source / 'src/compiler/glsl/float64.glsl'), str(out / 'shaders/float64_spv.h'),
                    'glslangValidator', '--vn', 'float64_spv_source', '--glsl-version', '450', '-Olib'],
                   [out / 'shaders/float64_spv.h'], env=env)
    (out / 'ds').mkdir(exist_ok=True)
    generate_files(['python3', str(source / 'src/intel/ds/intel_tracepoints.py'),
                    '-p', str(source / 'src/util/perf'),
                    '--utrace-hdr', str(out / 'ds/intel_tracepoints.h'),
                    '--perfetto-hdr', str(out / 'ds/intel_tracepoints_perfetto.h'),
                    '--utrace-src', str(out / 'ds/intel_tracepoints.c')],
                   [out / 'ds/intel_tracepoints.h', out / 'ds/intel_tracepoints_perfetto.h',
                    out / 'ds/intel_tracepoints.c'], env=env)
    trace = (upstream / 'anv_utrace.c').read_text()
    start = trace.index('enum intel_ds_stall_flag\nanv_pipe_flush_bit_to_ds_stall_flag(')
    end = trace.index('void anv_CmdBeginDebugUtilsLabelEXT(', start)
    write_changed(out / 'anv_native_stall.c', (trace[:trace.index('#include')] +
                  '#include "anv_private.h"\n' + trace[start:end] +
                  trace[trace.index('void\nanv_device_utrace_emit_gfx_copy_buffer('):
                        trace.index('static void\nanv_device_utrace_emit_cs_copy_buffer(')]).encode())
    entries = json.loads((build / 'compile_commands.json').read_text())
    entry = next(e for e in entries if e['file'].endswith('/vk_device.c'))
    includes = [out, work / 'target-intel-device', upstream, source / 'src/intel/ds',
                build / 'src/intel/blorp', build / 'src/intel/shaders',
                source / 'src/intel', source / 'src/intel/common', source / 'src/intel/shaders', source / 'src/intel/genxml', build / 'src/intel', build / 'src/intel/dev',
                build / 'src/intel/compiler/gen', build / 'src/intel/compiler/brw',
                build / 'src/intel/compiler/jay',
                source / 'src/compiler', source / 'src/compiler/nir',
                build / 'src/compiler', build / 'src/compiler/nir',
                source / 'src/vulkan/wsi', build / 'src/vulkan/wsi', source / 'src/vulkan/runtime',
                source / 'src/gallium/auxiliary', source / 'src', build / 'src',
                here.parents[1] / 'personality/libc/include']
    # First native frontend stage: Vulkan objects and shader lowering. The KMD,
    # physical device and generation-specific command emission are separate work.
    common = (source / 'src/intel/common/intel_common.c').read_text()
    common = remove_span(common, 'void intel_common_update_device_info(',
                         'void\nintel_compute_engine_async_threads_limit(')
    write_changed(out / 'intel_common.c', common.encode())
    aux = (source / 'src/intel/common/intel_aux_map.c').read_text()
    aux = replace_once(aux, '#include "intel_gem.h"', '#include "common/intel_gem.h"')
    write_changed(out / 'intel_aux_map.c', aux.encode())
    names = file_list((upstream / 'meson.build').read_text(), 'libanv_files')
    selected = {'anv_device.c', 'anv_queue.c', 'anv_allocator.c', 'anv_buffer.c', 'anv_buffer_view.c', 'anv_formats.c', 'anv_sampler.c',
                'anv_descriptor_set.c', 'anv_dgc_layout.c', 'anv_dgc_set.c',
                'anv_embedded_sampler.c', 'anv_image_view.c', 'anv_image.c',
                'anv_image_host_copy.c', 'anv_video.c', 'anv_shader.c', 'anv_shader_compile.c',
                'anv_pipeline_cache.c', 'anv_cmd_buffer.c', 'anv_batch_chain.c', 'anv_event.c',
                'anv_physical_device.c', 'anv_va.c', 'anv_measure.c', 'anv_rmv.c',
                'anv_blorp.c', 'anv_internal_kernels.c', 'anv_astc_emu.c',
                'anv_shader_heap.c', 'anv_slab_bo.c', 'anv_util.c'}
    if selected - set(names):
        raise ValueError('pinned ANV source list changed: ' + ', '.join(sorted(selected - set(names))))
    sources = [upstream / name for name in names if name in selected or
               (name.startswith('anv_nir_') and name.endswith('.c'))]
    sources += [upstream / 'genX_shader.c', upstream / 'genX_init_state.c',
                upstream / 'genX_cmd_buffer.c', upstream / 'genX_gfx_state.c',
                upstream / 'genX_cmd_draw.c', upstream / 'genX_cmd_compute.c',
                upstream / 'genX_gpu_memcpy.c', upstream / 'genX_query.c', upstream / 'genX_cmd_video.c',
                upstream / 'genX_simple_shader.c', upstream / 'genX_blorp_exec.c',
                out / 'ds/intel_tracepoints.c',
                *[source / 'src/intel/common' / name for name in (
                    'intel_uuid.c', 'intel_compute_slm.c',
                    'intel_debug_identifier.c', 'intel_l3_config.c', 'intel_urb_config.c',
                    'intel_sample_positions.c', 'intel_measure.c')], out / 'intel_common.c', out / 'intel_aux_map.c']
    sources += [out / 'anv_instance.c', out / 'anv_entrypoints.c', out / 'anv_drirc.c',
                here / 'anv_native_instance.c', here / 'anv_native_device.c', here / 'anv_native_render.c',
                here / 'anv_native_trace.c', out / 'anv_native_stall.c', here / 'anv_native_memory.c', here / 'anv_native_kmd.c', here / 'anv_native_table.c', here / 'anv_native_queue.c']
    # Copy adapted-private consumers: quoted includes must resolve to the native
    # header before the original directory, regardless of compiler include order.
    for i, path in enumerate(sources):
        if path.parent == upstream:
            adapt = {'genX_query.c': adapt_queries, 'anv_device.c': adapt_device, 'anv_queue.c': adapt_queue, 'anv_allocator.c': adapt_allocator, 'anv_physical_device.c': adapt_physical,
                     'anv_image.c': lambda text: adapt_image_lifecycle(adapt_image(text)),
                     'anv_buffer.c': adapt_buffer, 'anv_batch_chain.c': adapt_batch_chain,
                     'anv_formats.c': adapt_formats, 'genX_init_state.c': adapt_init_state,
                     'genX_cmd_buffer.c': adapt_cmd_buffer}.get(path.name)
            content = adapt(path.read_text()).encode() if adapt else path.read_bytes()
            write_changed(out / path.name, content)
            sources[i] = out / path.name
    ninja = ['rule cc', '  command = $command', '  depfile = $out.d', '  deps = gcc',
             'rule archive', '  command = rm -f $out.tmp && ' + shlex.quote(str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar')) + ' rcs $out.tmp $in && mv $out.tmp $out']
    objects = []
    for path in sources:
        if path.name.startswith('genX_'):
            for ver, suffix in ((125, ''), (300, '_gfx30')):
                obj = out / (path.stem + suffix + '.o')
                command = nvk_command(entry, obj, path, includes)
                command += [f'-DGFX_VERx10={ver}', '-DANV_SUPPORT_RT=0', '-MD', '-MF', str(obj) + '.d', '-MT', str(obj)]
                ninja += ['build ' + ninja_path(obj) + ': cc ' + ninja_path(path),
                          '  command = ' + shlex.join(command).replace('$', '$$')]
                objects.append(obj)
        else:
            obj = out / (path.stem + '.o')
            command = nvk_command(entry, obj, path, includes)
            command += ['-DANV_SUPPORT_RT=0', '-MD', '-MF', str(obj) + '.d', '-MT', str(obj)]
            ninja += ['build ' + ninja_path(obj) + ': cc ' + ninja_path(path),
                      '  command = ' + shlex.join(command).replace('$', '$$')]
            objects.append(obj)
    archive = out / 'libanv_native_frontend.a'
    ninja += ['build ' + ninja_path(archive) + ': archive ' + ' '.join(ninja_path(p) for p in objects)]
    write_changed(out / 'build.ninja', ('\n'.join(ninja) + '\n').encode())
    subprocess.run(['ninja', '-f', str(out / 'build.ninja'), '-j4', str(archive)],
                   cwd=entry['directory'], env=env, check=True)
    symbols = subprocess.check_output([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-nm'),
                                       '--format=posix', str(archive)], env=env, text=True)
    verify_native_symbols(symbols)
    verify_shader_callback(symbols)
    write_changed(out / 'symbols.txt', symbols.encode())
    write_changed(out / 'frontend-result.json',
                  (json.dumps({'sources': [p.name for p in sources], 'gfx_version': 125,
                               'gpu_execution': False, 'linked_native_device': False}, indent=2) + '\n').encode())
