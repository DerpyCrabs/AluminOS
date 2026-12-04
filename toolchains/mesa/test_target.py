import unittest
from build_target import (
    verify_machines, verify_symbols, enable_intel_compiler, INTEL_ARCHIVES,
    native_isl_drm, native_fossilize_header, native_disk_cache_os,
    native_disk_cache_source, native_u_thread_source,
)


class CompileCommand(unittest.TestCase):
    def test_includes_follow_compiler_in_cached_host_commands(self):
        from target_bindings import target_command, binding_c_args
        entry = dict(arguments=['/usr/bin/ccache', 'cc', '-Iold', '-c', 'old.c', '-o', 'old.o'])
        command = target_command(entry, 'adapter.o', 'adapter.c', includes=['native'])
        self.assertEqual(command[:4], ['/usr/bin/ccache', 'cc', '-Inative', '-Iold'])
        self.assertEqual(binding_c_args(command), ['-Inative', '-Iold'])


class IntelCompilerAdmission(unittest.TestCase):
    def test_enables_native_compiler_without_linux_vulkan_or_legacy_elk(self):
        text="with_intel_vk = drivers.contains('intel')\nwith_any_intel = [\n  with_intel_vk,\n].contains(true)\n"
        adapted=enable_intel_compiler(text)
        self.assertIn("host_machine.system() == 'aluminos'", adapted)
        self.assertIn("with_intel_vk = drivers.contains('intel')", adapted)
        self.assertNotIn('with_intel_vk = true', adapted)
        self.assertTrue(all('elk' not in name and name.endswith('.a') for name in INTEL_ARCHIVES))
        for changed in ('', text+text):
            with self.assertRaises(ValueError):enable_intel_compiler(changed)


class IntelNativeShaders(unittest.TestCase):
    def test_admits_real_kernels_without_linux_driver(self):
        from build_target import enable_intel_native_shaders
        original = """if with_intel_hasvk or with_intel_vk or with_gallium_crocus or with_gallium_iris
  subdir('blorp')
endif
if with_intel_vk or with_gallium_iris
  subdir('shaders')
endif
if with_intel_vk
  subdir('vulkan')
endif
"""
        adapted = enable_intel_native_shaders(original)
        self.assertEqual(adapted.count("host_machine.system() == 'aluminos'"), 2)
        self.assertIn("if with_intel_vk\n  subdir('vulkan')", adapted)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): enable_intel_native_shaders(changed)


class NativeIsl(unittest.TestCase):
    def test_preserves_upstream_constants_without_importing_ioctl(self):
        source = '#include "drm-uapi/i915_drm.h"\nint values[]={I915_TILING_NONE,I915_TILING_X,I915_TILING_Y};\n'
        drm = '#define I915_TILING_NONE 0\n#define I915_TILING_X 1\n#define I915_TILING_Y 2\n'
        adapted = native_isl_drm(source, drm)
        self.assertNotIn('i915_drm.h', adapted)
        self.assertIn('#define I915_TILING_Y 2', adapted)
        for changed_source, changed_drm in [(source + 'I915_TILING_NEW', drm), (source, ''), (source, drm + drm), ('', drm)]:
            with self.assertRaises(ValueError):native_isl_drm(changed_source, changed_drm)


class NativeDiskCache(unittest.TestCase):
    def test_enables_fossilize_single_file_and_heap_index_on_aluminos(self):
        header = (
            '#ifdef HAVE_FLOCK\n#define FOZ_DB_UTIL 1\n#endif\n'
            'struct foz_db {\n   struct foz_dbs_list_updater updater;\n};\n'
        )
        adapted_h = native_fossilize_header(header)
        self.assertIn('defined(HAVE_FLOCK) || defined(__aluminos__)', adapted_h)
        self.assertIn('aluminos_dat_flushed', adapted_h)
        for bad in ('', header + header):
            with self.assertRaises(ValueError): native_fossilize_header(bad)
        os_c = (
            'bool\ndisk_cache_mmap_cache_index(void *mem_ctx, struct disk_cache *cache)\n{\n   return false;\n}\n'
            'void\ndisk_cache_destroy_mmap(struct disk_cache *cache)\n{\n   munmap(cache->index_reserve, 0);\n}\n'
        )
        adapted_c = native_disk_cache_os(os_c)
        self.assertIn('cache->index_mmap = calloc(1, index_size);', adapted_c)
        self.assertIn('free(cache->index_mmap);', adapted_c)
        for bad in ('', os_c + os_c):
            with self.assertRaises(ValueError): native_disk_cache_os(bad)
        dc_c = (
            '   return util_queue_init(&cache->cache_queue, "disk$", 32, 4,\n'
            '   if (strcmp(driver_id, "make_check_uncompressed") == 0)\n'
            '      cache->compression_disabled = true;\n'
        )
        adapted_dc = native_disk_cache_source(dc_c)
        self.assertIn('util_queue_init(&cache->cache_queue, "disk$", 32, 1,', adapted_dc)
        self.assertIn('cache->compression_disabled = true;', adapted_dc)
        for bad in ('', dc_c + dc_c):
            with self.assertRaises(ValueError): native_disk_cache_source(bad)
        ut_c = '#if defined(HAVE_PTHREAD) && !DETECT_OS_FUCHIA\n'
        self.assertIn('!defined(__aluminos__)', native_u_thread_source(ut_c))
        for bad in ('', ut_c + ut_c):
            with self.assertRaises(ValueError): native_u_thread_source(bad)


class NativeAnvSymbols(unittest.TestCase):
    def test_private_shader_callback_requires_code_and_dispatch_table(self):
        from target_anv import verify_shader_callback
        valid = 'anv_shader_compile t 0 123\nanv_device_shader_ops D 0 70\n'
        verify_shader_callback(valid)
        for invalid in (valid.replace(' t 0 123', ' U'), valid.replace(' D 0 70', ' U'),
                        valid.replace('t 0 123', 't 0 0'), ''):
            with self.assertRaises(ValueError):verify_shader_callback(invalid)

    def test_linux_queries_and_conflicting_icd_exports_are_rejected(self):
        from target_anv import verify_native_symbols
        verify_native_symbols('anv_CreateBuffer T 0 10\naluminos_anv_enumerate U\n')
        for symbol in ('drmIoctl', 'ioctl', 'intel_ioctl', 'vk_drm_syncobj_create',
                       'anv_i915_device_init', 'anv_xe_queue_exec_locked', 'mmap', 'munmap',
                       'os_create_anonymous_file', 'anv_gem_handle_to_fd'):
            for kind in ('U', 'w'):
                with self.assertRaises(ValueError):
                    verify_native_symbols(symbol + ' ' + kind + '\n')
        for kind in ('T', 'W'):
            with self.assertRaises(ValueError):
                verify_native_symbols('vk_icdGetInstanceProcAddr ' + kind + ' 0 10\n')


class TargetArchives(unittest.TestCase):
    def test_all_members_must_have_target_machine(self):
        x86 = '  Machine: Advanced Micro Devices X86-64\n'
        verify_machines(x86 * 2, 2)
        arm = '  Machine: AArch64\n'
        verify_machines(arm * 2, 2, 'aarch64')
        with self.assertRaises(ValueError):
            verify_machines(arm + x86, 2, 'aarch64')
        for text, count in [(x86, 2), ('', 0), (x86 + '  Machine: AArch64\n', 2)]:
            with self.assertRaises(ValueError):
                verify_machines(text, count)

    def test_undefined_symbol_does_not_prove_implementation(self):
        verify_symbols('nir_shader_create T 0 10\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create U\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create T 0 10\n', ['nir_opt_algebraic'])

class NativeAnvMemory(unittest.TestCase):
    def test_lifetime_ranges_concurrency_and_quarantine(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-memory')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root), str(root / 'anv_native_memory.c'),
                            str(root / 'fixtures/anv_native_memory.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvKmd(unittest.TestCase):
    def test_null_heap_dispatch_rejects_sparse_and_propagates_retirement_failure(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-kmd')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-ffunction-sections', '-fdata-sections', '-Wl,--gc-sections',
                            '-I' + str(root / 'fixtures/anv_kmd'), '-I' + str(root),
                            str(root / 'anv_native_memory.c'), str(root / 'fixtures/anv_kmd.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvDevice(unittest.TestCase):
    def test_single_queue_admission_and_owner_lifecycle(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-device')
            subprocess.run(['cc', '-std=gnu11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root / 'fixtures/anv_device'), '-I' + str(root),
                            str(root / 'fixtures/anv_device.c'), str(root / 'anv_native_device.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeTrianglePixels(unittest.TestCase):
    def test_golden_spans_poison_stale_frame_and_every_corrupted_component(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'triangle-pixels')
            subprocess.run(['cc', '-O2', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/native_triangle_pixels.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvTrace(unittest.TestCase):
    def test_disabled_capture_has_real_cpu_context_lifetime(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-trace')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root / 'fixtures/anv_trace'),
                            str(root / 'fixtures/anv_trace.c'), str(root / 'anv_native_trace.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvResourceAdmission(unittest.TestCase):
    def test_buffer_rejection_preserves_bind_function_and_normal_destruction(self):
        from target_anv_image import adapt_buffer
        prefix = "void bind() {\n   buffer->address = ANV_NULL_ADDRESS;\n}\n"
        original = prefix + """VkResult anv_CreateBuffer(args)
{
   allocate();
   buffer->address = ANV_NULL_ADDRESS;
   if (anv_buffer_is_sparse(buffer)) {
      allocate_sparse();
   }
   ANV_RMV(buffer_create, device, false, buffer);
   publish();
}
void destroy()
{
   if (anv_buffer_is_sparse(buffer)) {
      assert(buffer->address.offset == buffer->sparse_data.address);
      anv_free_sparse_bindings(device, &buffer->sparse_data);
      ANV_ADDR_BINDING_REPORT_ADDR_UNBIND(device, &buffer->vk.base,
                                          buffer->vk.device_address,
                                          buffer->sparse_data.size);
   } else {
      release_normal();
   }
}
"""
        adapted = adapt_buffer(original)
        self.assertTrue(adapted.startswith(prefix))
        self.assertIn('allocate();', adapted)
        self.assertIn('vk_buffer_destroy(&device->vk, pAllocator, &buffer->vk);', adapted)
        self.assertIn('return VK_ERROR_FEATURE_NOT_PRESENT;', adapted)
        self.assertIn('release_normal();', adapted)
        self.assertNotIn('allocate_sparse();', adapted)
        self.assertNotIn('anv_free_sparse_bindings', adapted)


class NativeAnvPhysical(unittest.TestCase):
    def test_native_trace_callbacks_are_not_advertised(self):
        from target_anv import adapt_init_state
        original = "\n".join('   pdevice->' + field + ' = genX(' + field + ');'
                             for field in ('cmd_emit_timestamp', 'cmd_capture_data'))
        adapted = adapt_init_state(original)
        self.assertNotIn('= genX(', adapted)
        self.assertEqual(adapted.count('= NULL;'), 2)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): adapt_init_state(changed)

    def test_native_format_queries_reject_sparse_and_ray_tracing(self):
        from target_anv import adapt_formats
        original = """      if (isl_mod_info->supports_clear_color && plane_format.isl_format !=
          blorp_copy_get_color_format(&physical_device->isl_dev,
                                      plane_format.isl_format)) {
         flags &= ~VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT;
      }
      if (devinfo->has_ray_tracing) {
         vk_acceleration_struct_vtx_format_supported(vk_format);
      }
   }

   if (vbo_format) { vertex_features(); }
   if (is_sparse) {
      if (anv_sparse_image_check_support()) { sparse(); }
   }
   assert(sampleCounts != 0);
void anv_GetPhysicalDeviceSparseImageFormatProperties2(args)
{
   anv_sparse_calc_image_format_properties();
}
void anv_GetPhysicalDeviceExternalBufferProperties(args)
{
   external_properties();
}
"""
        adapted = adapt_formats(original)
        self.assertIn('if (is_sparse) goto unsupported;', adapted)
        self.assertIn('*pPropertyCount = 0;', adapted)
        self.assertIn('vertex_features();', adapted)
        self.assertIn('external_properties();', adapted)
        for unsupported in ('anv_sparse_', 'vk_acceleration_struct_', 'blorp_copy_'):
            self.assertNotIn(unsupported, adapted)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): adapt_formats(changed)

    def test_native_images_preserve_usage_and_disable_unadmitted_aux(self):
        from target_anv import adapt_image
        original = '   isl_surf_usage_flags_t isl_usage = isl_extra_usage;'
        import subprocess
        import tempfile
        from pathlib import Path
        source = """
#include <assert.h>
#include <stdbool.h>
typedef unsigned isl_surf_usage_flags_t;
enum { VK_IMAGE_ASPECT_COLOR_BIT=1, VK_IMAGE_USAGE_2_COLOR_ATTACHMENT_BIT_KHR=2,
       ISL_SURF_USAGE_DISPLAY_BIT=4, ISL_SURF_USAGE_DISABLE_AUX_BIT=8,
       VK_IMAGE_ASPECT_DEPTH_BIT=2, VK_IMAGE_USAGE_2_DEPTH_STENCIL_ATTACHMENT_BIT_KHR=4 };
static unsigned usage(unsigned aspect, unsigned vk_usage, unsigned isl_extra_usage) {
""" + adapt_image(original) + """
    return isl_usage;
}
int main(void) {
    const unsigned color = VK_IMAGE_ASPECT_COLOR_BIT, target = VK_IMAGE_USAGE_2_COLOR_ATTACHMENT_BIT_KHR;
    const unsigned display = ISL_SURF_USAGE_DISPLAY_BIT, disable = ISL_SURF_USAGE_DISABLE_AUX_BIT;
    const unsigned other = 16;
    assert(usage(color,target,other)==other);
    assert(usage(color,target,display)==(display|disable));
    assert(usage(color,target,disable)==disable);
    assert(usage(VK_IMAGE_ASPECT_DEPTH_BIT,VK_IMAGE_USAGE_2_DEPTH_STENCIL_ATTACHMENT_BIT_KHR,0)==0);
    assert(usage(VK_IMAGE_ASPECT_DEPTH_BIT,target,0)==0);
    assert(usage(color,0,0)==0);
    assert(usage(0,target,display)==(display|disable));
}
"""
        with tempfile.TemporaryDirectory() as directory:
            exe = Path(directory)/'image-usage'
            subprocess.run(['cc','-std=c11','-x','c','-o',str(exe),'-'],input=source,text=True,check=True)
            subprocess.run([exe],check=True)
        for changed in ('', original + original):
            with self.assertRaises(ValueError):adapt_image(changed)

    def test_factory_admission_capabilities_and_failure_cleanup(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-physical')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/anv_native_physical.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvQueue(unittest.TestCase):
    def test_internal_fence_uses_admitted_native_sync_type(self):
        from target_anv import adapt_batch_sync
        original = 'vk_sync_create(&device->vk, &device->physical->sync_syncobj_type, 0, 0, &submit->signal.sync);'
        self.assertEqual(adapt_batch_sync(original),
                         'vk_sync_create(&device->vk, device->physical->vk.supported_sync_types[0], 0, 0, &submit->signal.sync);')
        for changed in ('', original + original):
            with self.assertRaises(ValueError):adapt_batch_sync(changed)

    def test_wait_execute_signal_order_and_failure_quarantine(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-queue')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root / 'fixtures/anv_queue'), '-I' + str(root),
                            str(root / 'anv_native_queue.c'), str(root / 'anv_native_memory.c'),
                            str(root / 'fixtures/anv_queue.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvTable(unittest.TestCase):
    def test_stable_growth_failure_rollback_and_concurrent_indices(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-table')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root), str(root / 'anv_native_table.c'),
                            str(root / 'fixtures/anv_native_table.c'),
                            '-Wl,--wrap=calloc,--wrap=free', '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvWait(unittest.TestCase):
    def test_native_errno_contract_and_bounded_wait(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-wait')
            subprocess.run(['cc', '-std=c11', '-D_GNU_SOURCE', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), '-I' + str(root.parents[1] / 'personality/libc/include'),
                            str(root / 'fixtures/anv_native_wait.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class NativeExecBatch(unittest.TestCase):
    def test_order_capacity_and_incomplete_methods(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'native-exec-batch')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/native_exec_batch.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class NativeTime(unittest.TestCase):
    def test_sleep_preserves_remaining_time_and_stops_on_permanent_error(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'native-time')
            subprocess.run(['cc', '-std=c11', '-D_POSIX_C_SOURCE=200809L', '-Wall', '-Wextra',
                            '-Werror', '-I' + str(root), str(root / 'fixtures/native_time.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class TargetBindings(unittest.TestCase):
    def test_only_literal_upstream_binding_options(self):
        from target_bindings import meson_strings
        text = "args = [\n  bindgen_output_args,\n  '--allowlist-type', 'nir_.*',\n]\n"
        self.assertEqual(meson_strings(text, 'args'), ['--allowlist-type', 'nir_.*'])
        with self.assertRaises((ValueError, SyntaxError)):
            meson_strings('args = [\n unexpected_variable,\n]\n', 'args')




class TargetNakSources(unittest.TestCase):
    def test_uses_c_sources_only_and_rejects_paths(self):
        from target_nak_c import source_files
        self.assertEqual(source_files("libnak_c_files = files(\n 'nak.h', 'nak_nir.c',\n)"), ['nak_nir.c'])
        with self.assertRaises(ValueError):
            source_files("libnak_c_files = files(\n '../outside.c',\n)")

    def test_ninja_path_escaping(self):
        from target_nak_c import ninja_path
        self.assertEqual(ninja_path('/a b/c$d:e'), '/a$ b/c$$d$:e')


    def test_unknown_nil_config_is_rejected(self):
        from target_nak_c import native_nil_config
        with self.assertRaises(ValueError):
            native_nil_config('includes = []\n')


if __name__ == '__main__':
    unittest.main()
