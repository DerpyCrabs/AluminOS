import unittest
import tempfile
from pathlib import Path
from target_nvk import adapt, file_list, replace_once, native_fourcc, nvk_command, verify_no_kernel_winsys, native_build_id, native_cache_header


class NativeNvkSources(unittest.TestCase):
    def test_build_identity_tracks_sources_not_locations_or_run_output(self):
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            a, b = Path(first), Path(second)
            for root in (a, b):
                (root / 'sources.json').write_text('{"sha": "pinned"}')
                (root / 'backend.c').write_text('original')
            original = native_build_id(a)
            self.assertEqual(len(original), 32)
            self.assertEqual(original, native_build_id(b))
            (a / 'run.log').write_text('diagnostic')
            self.assertEqual(original, native_build_id(a))
            (a / 'backend.c').write_text('changed')
            self.assertNotEqual(original, native_build_id(a))
            (a / 'backend.c').write_text('original')
            (a / 'fixtures').mkdir()
            (a / 'fixtures' / 'composite.vert.spvasm').write_text('OpCapability Shader')
            shader_id = native_build_id(a)
            self.assertNotEqual(original, shader_id)
            (a / 'fixtures' / 'composite.vert.spvasm').write_text('changed shader')
            self.assertNotEqual(shader_id, native_build_id(a))
            before_header = native_build_id(a)
            (a / 'fixtures' / 'video.h').write_text('const unsigned char frame[]={1};')
            self.assertNotEqual(before_header, native_build_id(a))
            (a / 'sources.json').write_text('{"sha": "updated"}')
            self.assertNotEqual(original, native_build_id(a))

    def test_architecture_fence_is_selected_explicitly_and_part_of_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            header = native_cache_header(root, 'x86_64')
            header.parent.mkdir(parents=True)
            header.write_text('first fence')
            source = root / 'toolchains/mesa'
            source.mkdir(parents=True)
            before = native_build_id(source, header)
            header.write_text('changed fence')
            self.assertNotEqual(before, native_build_id(source, header))
            with self.assertRaisesRegex(ValueError, 'not qualified'):
                native_cache_header(root, 'aarch64')

    def test_instance_owns_native_context(self):
        result = adapt('nvk_instance.h', '// SPDX-License-Identifier: MIT\nstruct x {\n   struct vk_instance vk;\n};')
        self.assertIn('void *native_context;', result)

    def test_video_queue_binds_the_native_allocated_object(self):
        source = ('// SPDX-License-Identifier: MIT\n#include "nvk_queue.h"\n'
                  '      result = nvk_push_video_decode_state_init(queue, p);')
        source += (Path(__file__).parent / 'fixtures/nvk_queue_submit.txt').read_text()
        result = adapt('nvk_queue.c', source)
        self.assertIn('aluminos_nvk_video_class(dev->nvkmd, &object)', result)
        self.assertIn('const uint32_t bind[] = {0x20018000, object}', result)
        self.assertNotIn('nvk_push_video_decode_state_init', result)
        self.assertIn('nvk_native_exec_batch_flush(&batch', result)
        self.assertNotIn('STACK_ARRAY(struct nvkmd_ctx_exec', result)
        with self.assertRaises(ValueError):
            adapt('nvk_queue.c', source.replace('queue, p', 'queue, changed'))

    def test_upstream_mapping_failure_does_not_decrement_zero_count(self):
        source = ('// SPDX-License-Identifier: MIT\n#include "nouveau/nvkmd_nouveau.h"\n'
                  'VkResult\nnvkmd_try_create_pdev_for_drm(void) {}\n'
                  'VkResult MUST_CHECK\nnvkmd_dev_alloc_mem(void);\n'
                  '         if (result == VK_SUCCESS)\n            mem->map = map;\n'
                  '      if (result == VK_SUCCESS)\n         mem->map_cnt++;\n'
                  '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_range(map + offset_B, range_B);\n   }\n'
                  '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_inval_range(map + offset_B, range_B);\n   }\n')
        result = adapt('nvkmd/nvkmd.c', source)
        self.assertNotIn('mem->map_cnt--', result)
        self.assertIn('if (result == VK_SUCCESS)\n         mem->map_cnt++', result)

    def test_native_sync_hooks_take_precedence_without_cache_flush(self):
        source = ('// SPDX-License-Identifier: MIT\n#include "nouveau/nvkmd_nouveau.h"\n'
                  'VkResult\nnvkmd_try_create_pdev_for_drm(void) {}\n'
                  'VkResult MUST_CHECK\nnvkmd_dev_alloc_mem(void);\n'
                  '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_range(map + offset_B, range_B);\n   }\n'
                  '   if (util_has_cache_ops()) {\n      void *map = client_map ? mem->client_map : mem->map;\n      util_flush_inval_range(map + offset_B, range_B);\n   }\n')
        result = adapt('nvkmd/nvkmd.c', source)
        self.assertIn('if (mem->ops->sync_to_gpu != NULL) {\n      mem->ops->sync_to_gpu(mem, offset_B, range_B);\n   } else if (util_has_cache_ops())', result)
        self.assertIn('if (mem->ops->sync_from_gpu != NULL) {\n      mem->ops->sync_from_gpu(mem, offset_B, range_B);\n   } else if (util_has_cache_ops())', result)
        self.assertEqual(result.count('util_flush_range(map + offset_B, range_B)'), 1)
        self.assertEqual(result.count('util_flush_inval_range(map + offset_B, range_B)'), 1)

    def test_arena_writer_fence_precedes_dirty_publication(self):
        import re
        import subprocess
        from tempfile import TemporaryDirectory
        upstream = (Path(__file__).parent / 'fixtures/nvk_mem_arena_dirty.h').read_text()
        adapted = adapt('nvk_mem_arena.h', upstream)
        body = re.search(r'static inline void\s+nvk_mem_arena_set_map_dirty\(.*?\n}', adapted, re.S)
        self.assertIsNotNone(body)
        harness = ("#include <assert.h>\n#include <stdint.h>\n"
                   "struct nvk_mem_arena { uint32_t map_dirty; };\n"
                   "static int phase;\n"
                   "static void test_fence(void) { assert(phase == 1); phase = 2; }\n"
                   "static void test_publish(uint32_t *p, uint32_t v) { assert(phase == 2); *p = v; phase = 3; }\n"
                   "#define aluminos_nvk_wc_store_fence test_fence\n"
                   "#define p_atomic_set test_publish\n" + body.group(0) + "\n"
                   "int main(void) { struct nvk_mem_arena a = {0}; phase = 1; "
                   "nvk_mem_arena_set_map_dirty(&a); assert(phase == 3 && a.map_dirty == 1); }\n")
        with TemporaryDirectory() as tmp:
            source, binary = Path(tmp) / 'fence.c', Path(tmp) / 'fence'
            source.write_text(harness)
            subprocess.run(['cc', '-std=c11', '-Wall', '-Werror', str(source), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_strict_pinned_edits(self):
        self.assertEqual(replace_once('abc', 'b', 'd'), 'adc')
        for text in ('ac', 'abbc'):
            with self.assertRaises(ValueError): replace_once(text, 'b', 'd')

    def test_source_lists_reject_escape_and_expressions(self):
        self.assertEqual(file_list("sources = files(\n 'a.c', 'sub/b.c',\n)", 'sources'), ['a.c', 'sub/b.c'])
        for item in ("'../a.c'", "'/a.c'", 'variable'):
            with self.assertRaises((ValueError, SyntaxError)):
                file_list('sources = files(\n ' + item + ',\n)', 'sources')

    def test_native_factory_consumes_owned_device(self):
        text = ('// SPDX-License-Identifier: MIT\nVkResult nvk_create_drm_physical_device('
                'struct vk_instance *vk_instance, struct _drmDevice *drm_device, '
                'struct vk_physical_device **pdev_out);')
        result = adapt('nvk_physical_device.h', text)
        self.assertIn('nvk_create_native_physical_device', result)
        self.assertIn('struct nvkmd_pdev *nvkmd', result)
        self.assertNotIn('_drmDevice', result)

    def test_metadata_does_not_import_kernel_abi(self):
        result = native_fourcc('#include "drm.h"\nstatic __u64 modifier(__u32 x) { return x; }')
        self.assertEqual(result, '#include <stdint.h>\nstatic uint64_t modifier(uint32_t x) { return x; }')
        with self.assertRaises(ValueError): native_fourcc('#include "other.h"')

    def test_driver_uses_sdk_abi_without_runtime_only_msvc_checks(self):
        entry = {'arguments': ['clang', '--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                              '-Werror=pointer-arith', '-Werror=vla', '-Wgnu-pointer-arith',
                              '-Werror=format', '-o', 'old.o', '-c', 'old.c']}
        self.assertEqual(nvk_command(entry, 'new.o', 'new.c'),
                         ['clang', '--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                          '-Werror=format', '-o', 'new.o', '-c', 'new.c'])

    def test_kernel_winsys_symbols_are_not_admitted(self):
        verify_no_kernel_winsys('nil_drm_format_mods_for_format U\naluminos_nvk_enumerate U\n')
        for name in ('drmCommandWriteRead', 'nouveau_ws_context_new', 'vk_drm_syncobj_copy_payloads', 'nvkmd_nouveau_try_create_pdev'):
            with self.assertRaises(ValueError): verify_no_kernel_winsys(name + ' U\n')

    def test_non_mit_source_is_rejected(self):
        with self.assertRaises(ValueError): adapt('nvk_device.c', '/* SPDX-License-Identifier: GPL-2.0 */')
