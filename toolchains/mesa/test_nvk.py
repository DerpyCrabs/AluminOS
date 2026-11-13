import unittest
import tempfile
from pathlib import Path
from target_nvk import adapt, file_list, replace_once, native_fourcc, nvk_command, verify_no_kernel_winsys, native_build_id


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
                  '      if (result == VK_SUCCESS)\n         mem->map_cnt++;\n')
        result = adapt('nvkmd/nvkmd.c', source)
        self.assertNotIn('mem->map_cnt--', result)
        self.assertIn('if (result == VK_SUCCESS)\n         mem->map_cnt++', result)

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
