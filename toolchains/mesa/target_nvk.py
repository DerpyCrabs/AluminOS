#!/usr/bin/env python3
"""Build NVK's Vulkan frontend against the native SDK, without Nouveau winsys."""
import ast
import hashlib
import json
from pathlib import Path
import shlex
import struct
import subprocess

from generated import generate_files
from target_bindings import target_command, meson_strings, architecture
from target_nak_c import write_changed, ninja_path
from target_nvk_rust import generate_header, generate_bindings


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError('pinned NVK source changed: ' + old[:80])
    return text.replace(old, new)


def native_cache_header(repository, target):
    if target not in ('x86_64', 'aarch64'):
        raise ValueError('native NVK cache ordering is not qualified for ' + target)
    return repository / 'arch' / target / 'nvk_native_cache.h'



def native_build_id(root, cache_header=None):
    # Include pinned dependencies and all native adapters, in stable path order.
    digest = hashlib.sha256()
    paths = list(root.iterdir()) + list((root / "native").rglob("*.rs")) + list((root / "fixtures").rglob("*"))
    for path in sorted(paths):
        if path.is_file() and path.suffix in ('.c', '.h', '.py', '.rs', '.json', '.spvasm'):
            data = path.read_bytes()
            digest.update(path.relative_to(root).as_posix().encode() + b'\0')
            digest.update(len(data).to_bytes(8, 'little'))
            digest.update(data)
    cache_header = cache_header or native_cache_header(Path(__file__).resolve().parents[2], architecture())
    data = cache_header.read_bytes()
    digest.update(f'arch/{cache_header.parent.name}/nvk_native_cache.h\0'.encode())
    digest.update(len(data).to_bytes(8, 'little'))
    digest.update(data)
    return digest.digest()


def native_fourcc(text):
    # This MIT header describes image metadata. It needs fixed-width integers,
    # not the ioctl declarations brought in by drm.h on Linux/BSD.
    text = replace_once(text, '#include "drm.h"', '#include <stdint.h>')
    return text.replace('__u32', 'uint32_t').replace('__u64', 'uint64_t')


def file_list(text, name):
    body = text.split(name + ' = files(\n', 1)[1].split('\n)', 1)[0]
    names = ast.literal_eval('(' + body + ')')
    if not isinstance(names, tuple) or not all(isinstance(n, str) and
            not Path(n).is_absolute() and '..' not in Path(n).parts for n in names):
        raise ValueError('unexpected Mesa source list')
    return list(names)


def adapt(name, text):
    if 'SPDX-License-Identifier: MIT' not in text:
        raise ValueError('expected MIT NVK source: ' + name)
    if name == 'nvkmd/nvkmd.c':
        text = replace_once(text, '#include "nouveau/nvkmd_nouveau.h"\n', '')
        text = replace_once(text, '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_range(map + offset_B, range_B);',
                            '   if (mem->ops->sync_to_gpu != NULL) {\n      mem->ops->sync_to_gpu(mem, offset_B, range_B);\n   } else if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_range(map + offset_B, range_B);')
        text = replace_once(text, '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_inval_range(map + offset_B, range_B);',
                            '   if (mem->ops->sync_from_gpu != NULL) {\n      mem->ops->sync_from_gpu(mem, offset_B, range_B);\n   } else if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_inval_range(map + offset_B, range_B);')
        start = text.index('VkResult\nnvkmd_try_create_pdev_for_drm(')
        end = text.index('VkResult MUST_CHECK\nnvkmd_dev_alloc_mem(', start)
        text = text[:start] + text[end:]
    elif name == 'nvk_mem_arena.h':
        text = replace_once(text, '#include "nvkmd/nvkmd.h"',
                            '#include "nvkmd/nvkmd.h"\n#include "nvk_native_cache.h"')
        text = replace_once(text, '   return p_atomic_set(&arena->map_dirty, 1);',
                            '   aluminos_nvk_wc_store_fence();\n   return p_atomic_set(&arena->map_dirty, 1);')
    elif name in ('nvk_physical_device.c', 'nvk_physical_device.h'):
        text = replace_once(text, 'nvk_create_drm_physical_device(', 'nvk_create_native_physical_device(')
        text = replace_once(text, 'struct _drmDevice *drm_device,', 'struct nvkmd_pdev *nvkmd,')
        if name.endswith('.c'):
            text = replace_once(text, '      .KHR_swapchain = true,', '')
            text = replace_once(text, '   struct vk_features supported_features;', '   supported_extensions.KHR_swapchain = true;\n   supported_extensions.KHR_incremental_present = true;\n   supported_extensions.KHR_swapchain_mutable_format = true;\n   supported_extensions.KHR_present_id = true;\n   supported_extensions.KHR_present_wait = true;\n   struct vk_features supported_features;')
            text = replace_once(text, '#include "nvk_instance.h"', '#include "nvk_instance.h"\n#include "nvk_native.h"')
            for include in ('nvkmd/nouveau/nvkmd_nouveau.h', 'vk_drm_syncobj.h'):
                text = replace_once(text, '#include "' + include + '"\n', '')
            text = replace_once(text, '#include <sys/sysmacros.h>\n', '')
            text = replace_once(text, '   vk_physical_device_dispatch_table_from_entrypoints(\n      &dispatch_table, &wsi_physical_device_entrypoints, false);\n', '')
            start = text.index('   struct nvkmd_pdev *nvkmd;\n', text.index('nvk_create_native_physical_device('))
            end = text.index("   /* We don't support anything pre-Kepler */", start)
            text = text[:start] + text[end:]
            start = text.index('   if (nvkmd->drm.render_dev) {')
            end = text.index('   result = vk_physical_device_init(', start)
            text = text[:start] + text[end:]
            # No descriptor-based external sharing or CUDA module import is
            # implemented by the native backend. Never advertise those paths.
            marker = '   struct vk_features supported_features;'
            disabled = ('KHR_external_fence_fd', 'KHR_external_memory_fd', 'KHR_external_semaphore_fd',
                        'EXT_external_memory_dma_buf', 'EXT_image_drm_format_modifier',
                        'EXT_physical_device_drm', 'NVX_binary_import', 'NVX_image_view_handle',
                        'KHR_calibrated_timestamps', 'EXT_calibrated_timestamps')
            text = replace_once(text, marker, ''.join('   supported_extensions.' + n + ' = false;\n'
                                                     for n in disabled) + '\n' + marker)
            text = replace_once(text, '      if (pdev->info.cls_eng3d >= MAXWELL_A) {',
                                '      if (pdev->info.bar_size_B > 0 && pdev->info.cls_eng3d >= MAXWELL_A) {')
            for feature in ('sparseBinding', 'sparseResidency2Samples', 'sparseResidency4Samples',
                            'sparseResidency8Samples', 'sparseResidencyAliased', 'sparseResidencyBuffer',
                            'sparseResidencyImage2D', 'sparseResidencyImage3D'):
                text = replace_once(text, '.' + feature + ' = info->cls_eng3d >= MAXWELL_B,',
                                    '.' + feature + ' = false,')
            for feature in ('sparseImageFloat32Atomics', 'sparseImageFloat32AtomicAdd',
                            'bufferDeviceAddressCaptureReplay', 'bufferDeviceAddressCaptureReplayEXT'):
                text = replace_once(text, '.' + feature + ' = true,', '.' + feature + ' = false,')
            text = replace_once(text, '.sparseImageInt64Atomics = info->cls_eng3d >= MAXWELL_A,',
                                '.sparseImageInt64Atomics = false,')
            text = replace_once(text, '.apiVersion = nvk_get_vk_version(info),',
                                '.apiVersion = VK_API_VERSION_1_3,')
            text = text.replace('VK_QUEUE_SPARSE_BINDING_BIT', '0')
            text = replace_once(text, 'os_get_gpu_heap_size(instance->drirc.misc.heap_memory_percent,\n                           &instance->drirc.misc.heap_memory_percent)',
                                'aluminos_nvk_sysmem(&instance->vk, false)')
            start = text.index('   uint64_t sysmem_size_B = 0;', text.index('nvk_get_sysmem_heap_available('))
            end = text.index('\n}', start)
            text = text[:start] + '   return aluminos_nvk_sysmem(pdev->vk.instance, true);' + text[end:]
    elif name == 'nvk_queue.c':
        text = replace_once(text, '#include "nvk_queue.h"',
                            '#include "nvk_queue.h"\n#include "nvk_native_memory.h"\n#include "nvk_native_exec_batch.h"')

        # The native GR channel is shared across exclusive desktop clients.
        # Restore Mesa's per-queue hardware state after another device used it.
        text += """
VkResult aluminos_nvk_restore_queue(VkQueue handle)
{
   struct nvk_queue *queue = container_of(vk_queue_from_handle(handle), struct nvk_queue, vk);
   nvk_queue_heap_state_init(&queue->heap_state);
   nvk_queue_slm_state_finish(nvk_queue_device(queue), &queue->slm_state);
   nvk_queue_slm_state_init(&queue->slm_state);
   return nvk_queue_init_context_state(queue);
}
"""
        # Coalesce only inside one already dependency-ordered Vulkan submit.
        text = replace_once(text, 'static VkResult\nnvk_queue_submit_exec(', 'static VkResult\nnvk_queue_native_emit(void *data, uint32_t count,\n                      const struct nvkmd_ctx_exec *execs)\n{\n   struct nvk_queue *queue = data;\n   return nvkmd_ctx_exec(queue->exec_ctx, &queue->vk.base, count, execs);\n}\n\nstatic VkResult\nnvk_queue_submit_exec(')
        text = replace_once(text, '   for (unsigned i = 0; i < submit->command_buffer_count; i++) {\n      struct nvk_cmd_buffer *cmd =\n         container_of(submit->command_buffers[i], struct nvk_cmd_buffer, vk);\n      result = nvk_queue_exec_cmd_buffer(queue, cmd);\n      if (result != VK_SUCCESS)\n         return result;\n   }\n\n', '   /* Validate all method chains before publishing any part of this submit. */\n   for (unsigned i = 0; i < submit->command_buffer_count; i++) {\n      struct nvk_cmd_buffer *cmd =\n         container_of(submit->command_buffers[i], struct nvk_cmd_buffer, vk);\n      uint32_t chain = 0;\n      util_dynarray_foreach(&cmd->pushes, struct nvk_cmd_push, push) {\n         if (!push->range) continue;\n         if (++chain > NVK_NATIVE_EXEC_LIMIT) {\n            result = VK_ERROR_UNKNOWN;\n            return result;\n         }\n         if (!push->incomplete) chain = 0;\n      }\n      if (chain) { result = VK_ERROR_UNKNOWN; return result; }\n   }\n\n   struct nvk_native_exec_batch batch = {0};\n   for (unsigned i = 0; i < submit->command_buffer_count; i++) {\n      struct nvk_cmd_buffer *cmd =\n         container_of(submit->command_buffers[i], struct nvk_cmd_buffer, vk);\n      util_dynarray_foreach(&cmd->pushes, struct nvk_cmd_push, push) {\n         if (!push->range) continue;\n         struct nvkmd_ctx_exec exec = {\n            .addr = push->addr, .size_B = push->range,\n            .incomplete = push->incomplete, .no_prefetch = push->no_prefetch,\n         };\n         result = nvk_native_exec_batch_add(&batch, exec,\n                                            nvk_queue_native_emit, queue);\n         if (result != VK_SUCCESS) return result;\n      }\n   }\n   result = nvk_native_exec_batch_flush(&batch, nvk_queue_native_emit, queue);\n   if (result != VK_SUCCESS) return result;\n\n')
        # Native RM returns the actual allocated class and engine. Linux's
        # software object lookup (ENGINE_SW) does not exist in our channel.
        text = replace_once(text, '      result = nvk_push_video_decode_state_init(queue, p);',
                            '      uint32_t object = 0;\n'
                            '      result = aluminos_nvk_video_class(dev->nvkmd, &object);\n'
                            '      if (result == VK_SUCCESS) {\n'
                            '         const uint32_t bind[] = {0x20018000, object};\n'
                            '         nv_push_raw(p, bind, 2);\n'
                            '      }')
    elif name == 'nvk_image.c':
        text = replace_once(text, '      return wsi_common_create_swapchain_image(&pdev->wsi_device,\n                                               pCreateInfo,\n                                               pImage);',
                            '      return VK_ERROR_FEATURE_NOT_PRESENT;')
    elif name == 'nvk_shader.c':
        # The exact pinned constants are already emitted by compiler_layout.py
        # for standalone NAK. Keep one definition when the frontend is linked.
        start = text.index('const struct nak_constant_offset_info nak_const_offsets_base = {')
        end = text.index('\nstatic void\nshared_var_info', start)
        text = text[:start] + text[end:]
    elif name == 'nvk_instance.h':
        text = replace_once(text, '   struct vk_instance vk;',
                            '   struct vk_instance vk;\n   void *native_context;')
    elif name == 'nvk_device.c':
        text = replace_once(text, '   add_entrypoints(&b, &wsi_device_entrypoints, NVK_DISPATCH_TABLE_COUNT);\n', '')
        text = replace_once(text, '#include "vk_drm_syncobj.h"\n', '')
        text = replace_once(text, '      vk_device_set_drm_fd(&dev->vk, nvkmd_dev_get_drm_fd(dev->nvkmd));\n', '')
        text = replace_once(text, '      dev->vk.copy_sync_payloads = vk_drm_syncobj_copy_payloads;\n', '')
    elif name == 'nvk_instance.c':
        text = replace_once(text, '   .KHR_surface = true,', '')
        text = replace_once(text, 'static const struct vk_instance_extension_table instance_extensions = {', 'static const struct vk_instance_extension_table instance_extensions = {\n   .KHR_surface = true,')
        text = replace_once(text, '   vk_instance_dispatch_table_from_entrypoints(&dispatch_table,\n                                               &wsi_instance_entrypoints,\n                                               false);\n', '')
        text = replace_once(text, '.EXT_headless_surface = true,', '.EXT_headless_surface = false,')
        text = replace_once(text, '#include "nvk_instance.h"', '#include "nvk_instance.h"\n#include "nvk_native.h"')
        text = replace_once(text, '   instance->vk.physical_devices.try_create_for_drm =\n      nvk_create_drm_physical_device;',
                            '   instance->vk.physical_devices.enumerate = aluminos_nvk_enumerate;')
        text = replace_once(text, '   nvk_init_debug_flags(instance);',
                            '   instance->native_context = NULL;\n   nvk_init_debug_flags(instance);')
        text = replace_once(text, '   vk_free(&instance->vk.alloc, instance);',
                            '   aluminos_nvk_finish(instance->native_context);\n   vk_free(&instance->vk.alloc, instance);')
        start = text.index('   const struct build_id_note *note =')
        end = text.index('   *pInstance =', start)
        text = text[:start] + '''   if (!aluminos_nvk_build_id(instance->driver_build_sha,
                              sizeof(instance->driver_build_sha))) {
      result = vk_error(instance, VK_ERROR_INITIALIZATION_FAILED);
      goto fail_init;
   }

''' + text[end:]
    return text


def verify_no_kernel_winsys(symbols):
    for line in symbols.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[1] in ('U', 'w') and parts[0].startswith(
                ('drm', 'nouveau_ws_', 'vk_drm_', 'nvkmd_nouveau_')):
            raise ValueError('kernel winsys dependency in native NVK: ' + parts[0])


def nvk_command(entry, output, source, includes=()):
    # The runtime entry supplies the SDK ABI/include definitions. Its extra
    # MSVC portability checks are not part of upstream NVK's compile flags.
    msvc_only = {'-Werror=pointer-arith', '-Werror=vla',
                 '-Werror=gnu-empty-initializer', '-Wgnu-pointer-arith'}
    return [arg for arg in target_command(entry, output, source, includes) if arg not in msvc_only]


def run(work, sdk, env):
    source = work / 'target-source'
    upstream = source / 'src/nouveau/vulkan'
    out = work / 'target-nvk'
    out.mkdir(exist_ok=True)
    files = file_list((upstream / 'meson.build').read_text(), 'nvk_files')
    # NVX CUDA-module loading is optional; core Vulkan uses NAK, not libelf.
    files = [n for n in files if not n.startswith('nvkmd/nouveau/') and n != 'nvk_cubin.c']
    for name in files:
        dest = out / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        write_changed(dest, adapt(name, (upstream / name).read_text()).encode())
    write_changed(out / 'nil.h', b'#include "drm-uapi/drm_fourcc.h"\n' +
                  (work / 'target-nak-c/nil.h').read_bytes())
    generate_header(work)
    cache_header = native_cache_header(Path(__file__).resolve().parents[2], architecture())
    write_changed(out / 'nvk_native_cache.h', cache_header.read_bytes())
    write_changed(out / 'nvk_native_memory.h', Path(__file__).with_name('nvk_native_memory.h').read_bytes())
    write_changed(out / 'nvk_native_exec_batch.h', Path(__file__).with_name('nvk_native_exec_batch.h').read_bytes())
    write_changed(out / 'nvk_native.h', Path(__file__).with_name('nvk_native.h').read_bytes())
    build_id = native_build_id(Path(__file__).parent, cache_header)
    write_changed(out / 'nvk_native_build_id.h',
                  ('static const uint8_t native_build_id[] = {' + ','.join(map(str, build_id)) + '};\n').encode())
    shader_header = '#include <stdint.h>\n'
    for name in ('triangle.vert', 'triangle.frag', 'composite.vert', 'composite.frag', 'solid.frag'):
        shader = Path(__file__).with_name('fixtures') / (name + '.spvasm')
        spirv = out / (name + '.spv')
        subprocess.run(['spirv-as', '--target-env', 'spv1.3', str(shader), '-o', str(spirv)], env=env, check=True)
        subprocess.run(['spirv-val', '--target-env', 'vulkan1.1', str(spirv)], env=env, check=True)
        data = spirv.read_bytes()
        words = struct.unpack('<' + 'I' * (len(data) // 4), data)
        shader_header += 'static const uint32_t ' + name.replace('.', '_') + '[] = {' + ','.join(map(str, words)) + '};\n'
    write_changed(out / 'nvk_native_triangle.h', shader_header.encode())
    headers = source / 'src/nouveau/headers'
    previous = {}
    push_sources = []
    classes = meson_strings((headers / 'meson.build').read_text(), 'nv_classes')
    for cls in classes:
        original = headers / ('nvidia/classes/' + cls + '.h')
        prev = ['--prev-in-h', str(previous[cls[-2:]])] if cls[-2:] in previous else []
        generated = out / ('nv_push_' + cls)
        generate_files(['python3', str(headers / 'class_parser.py'), '--in-h', str(original), *prev,
                        '--out-h', str(generated) + '.h', '--out-c', str(generated) + '.c'],
                       [Path(str(generated) + '.h'), Path(str(generated) + '.c')], env=env)
        push_sources.append(Path(str(generated) + '.c'))
        previous[cls[-2:]] = original
    generate_files(['python3', str(headers / 'nv_push_class_dump_h.py'), '--classes', ' '.join(classes),
                    '--out-h', str(out / 'nv_push_class_dump.h')], [out / 'nv_push_class_dump.h'], env=env)
    xml = source / 'src/vulkan/registry/vk.xml'
    from native_loader import generate as generate_loader
    write_changed(out / 'nvk_native_loader.c', generate_loader(xml).encode())
    generate_files(['python3', str(source / 'src/vulkan/util/vk_entrypoints_gen.py'), '--xml', str(xml),
                    '--proto', '--weak', '--out-h', str(out / 'nvk_entrypoints.h'),
                    '--out-c', str(out / 'nvk_entrypoints.c'), '--prefix', 'nvk', '--beta', 'false'],
                   [out / 'nvk_entrypoints.h', out / 'nvk_entrypoints.c'], env=env)
    generate_files(['python3', str(upstream / 'nvk_drirc_gen.py'), '--import-path', str(source / 'src/util'),
                    '--drirc-src', str(out / 'nvk_drirc.c'), '--drirc-hdr', str(out / 'nvk_drirc.h'),
                    '--validate', str(upstream / '00-nvk-defaults.conf')],
                   [out / 'nvk_drirc.c', out / 'nvk_drirc.h'], env=env)
    host = work / 'host-build/src/compiler'
    cl = [upstream / n for n in file_list((upstream / 'meson.build').read_text(), 'nvkcl_files')]
    includes = [out, upstream, headers, headers / 'nvidia/classes', source / 'src']
    generate_files([str(host / 'clc/mesa_clc'), '-o', str(out / 'nvkcl.spv'), *map(str, cl), '--',
                    *['-I' + str(p) for p in includes], '-I' + str(source / 'src/compiler/libcl'), '-cl-std=cl2.0', '-D__OPENCL_VERSION__=200',
                    '-DHAVE___BUILTIN_FFS', '-DHAVE___BUILTIN_CLZ', '-DNDEBUG',
                    '-fmacro-prefix-map=' + str(source) + '/='], [out / 'nvkcl.spv'], env=env)
    subprocess.run(['spirv-val', str(out / 'nvkcl.spv')], check=True)
    generate_files([str(host / 'spirv/vtn_bindgen2'), str(out / 'nvkcl.spv'),
                    str(out / 'nvkcl.cpp'), str(out / 'nvkcl.h')],
                   [out / 'nvkcl.cpp', out / 'nvkcl.h'], env=env)
    entries = json.loads((work / 'target-build/compile_commands.json').read_text())
    entry = next(e for e in entries if e['file'].endswith('/vk_device.c'))
    cpp_entry = next(e for e in entries if e['file'].endswith('/u_qsort.cpp'))
    includes += [source / 'src/compiler', source / 'src/compiler/nir',
                 work / 'target-build/src/compiler/nir', work / 'target-build/src/compiler', work / 'target-nak-c', source / 'src/nouveau/compiler', source / 'src/nouveau/mme',
                 source / 'src/nouveau', source / 'src/vulkan/wsi', work / 'target-build/src/vulkan/wsi']
    sources = [out / n for n in files if n.endswith('.c')]
    sources.append(generate_bindings(work, entry,
                   nvk_command(entry, out / 'unused.o', out / 'unused.c'), includes, env))
    sources += [out / 'nvk_native_loader.c', Path(__file__).with_name('nvk_native_application.c'), Path(__file__).with_name('nvk_native_wsi_present.c'), Path(__file__).with_name('nvk_native_wsi_direct.c'), Path(__file__).with_name('nvk_native_swapchain_dispatch.c'), Path(__file__).with_name('nvk_native_swapchain.c'), Path(__file__).with_name('nvk_native_swapchain_image.c'), Path(__file__).with_name('nvk_native_wsi.c'), Path(__file__).with_name('nvk_native_wsi_dispatch.c'), Path(__file__).with_name('nvk_native_video.c'), Path(__file__).with_name('nvk_native_scene.c'), Path(__file__).with_name('nvk_native_scene_qualify.c'), Path(__file__).with_name('nvk_native_composite.c'), Path(__file__).with_name('nvk_native_texture.c'), Path(__file__).with_name('nvk_native_owner.c'), Path(__file__).with_name('nvk_native_dispatch.c'), Path(__file__).with_name('nvk_native_present.c'), Path(__file__).with_name('nvk_native_render.c'), Path(__file__).with_name('nvk_native_device.c'), Path(__file__).with_name('nvk_native.c'), Path(__file__).with_name('nvk_native_sync.c'), Path(__file__).with_name('nvk_native_memory.c'), out / 'nvk_entrypoints.c', out / 'nvk_drirc.c', out / 'nvkcl.cpp', headers / 'nv_push.c', *push_sources]
    mme = source / 'src/nouveau/mme'
    sources += [mme / n for n in file_list((mme / 'meson.build').read_text(), 'libnouveau_mme_files') if n.endswith('.c')]
    ninja = ['rule cc', '  command = $command', '  depfile = $out.d', '  deps = gcc',
             'rule archive', '  command = ' + shlex.quote(str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar')) + ' rcs $out $in']
    objects = []
    for path in sources:
        obj = out / (path.stem + '.o')
        command = nvk_command(cpp_entry if path.suffix == '.cpp' else entry, obj, path)
        if path.name == 'nvk_inline_wrappers.c':
            command += ['-Wno-missing-prototypes']
        command += ['-I' + str(p) for p in includes] + ['-MD', '-MF', str(obj) + '.d', '-MT', str(obj)]
        ninja += ['build ' + ninja_path(obj) + ': cc ' + ninja_path(path),
                  '  command = ' + shlex.join(command).replace('$', '$$')]
        objects.append(obj)
    archive = out / 'libnvk.a'
    ninja += ['build ' + ninja_path(archive) + ': archive ' + ' '.join(ninja_path(p) for p in objects)]
    write_changed(out / 'build.ninja', ('\n'.join(ninja) + '\n').encode())
    subprocess.run(['ninja', '-f', str(out / 'build.ninja'), '-j4', '-k', '0', str(archive)],
                   cwd=entry['directory'], env=env, check=True)
    undefined = subprocess.check_output([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-nm'),
                                         '--undefined-only', '--format=posix', str(archive)], env=env, text=True)
    (out / 'undefined-symbols.txt').write_text(undefined)
    verify_no_kernel_winsys(undefined)
