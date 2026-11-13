import unittest
from build_target import verify_machines, verify_symbols


class TargetArchives(unittest.TestCase):
    def test_all_members_must_have_target_machine(self):
        x86 = '  Machine: Advanced Micro Devices X86-64\n'
        verify_machines(x86 * 2, 2)
        for text, count in [(x86, 2), ('', 0), (x86 + '  Machine: AArch64\n', 2)]:
            with self.assertRaises(ValueError):
                verify_machines(text, count)

    def test_undefined_symbol_does_not_prove_implementation(self):
        verify_symbols('nir_shader_create T 0 10\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create U\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create T 0 10\n', ['nir_opt_algebraic'])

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

    def test_native_flags_preserved_when_compiling_generated_wrapper(self):
        from target_bindings import target_command
        entry = {'arguments': ['clang', '--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                               '-DVALUE=1', '-MD', '-MF', 'old.d', '-MQ', 'old.o',
                               '-o', 'old.o', '-c', 'old.c']}
        original = list(entry['arguments'])
        self.assertEqual(target_command(entry, 'new.o', 'new.c'),
                         ['clang', '--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                          '-DVALUE=1', '-o', 'new.o', '-c', 'new.c'])
        self.assertEqual(entry['arguments'], original)

    def test_binding_flags_keep_abi_but_not_symbol_visibility(self):
        from target_bindings import binding_c_args
        command = ['clang', '--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                   '-D__aluminos__=1', '-DNDEBUG', '-fvisibility=hidden', '-o', 'a.o', '-c', 'a.c']
        self.assertEqual(binding_c_args(command),
                         ['--target=x86_64-unknown-aluminos', '--sysroot=/sdk',
                          '-D__aluminos__=1', '-DNDEBUG'])


class TargetNakSources(unittest.TestCase):
    def test_uses_c_sources_only_and_rejects_paths(self):
        from target_nak_c import source_files
        self.assertEqual(source_files("libnak_c_files = files(\n 'nak.h', 'nak_nir.c',\n)"), ['nak_nir.c'])
        with self.assertRaises(ValueError):
            source_files("libnak_c_files = files(\n '../outside.c',\n)")

    def test_ninja_path_escaping(self):
        from target_nak_c import ninja_path
        self.assertEqual(ninja_path('/a b/c$d:e'), '/a$ b/c$$d$:e')

    def test_nil_config_omits_only_unneeded_drm_include(self):
        from target_nak_c import native_nil_config
        original = 'includes = ["nv_device_info.h", "util/format/u_format.h", "drm-uapi/drm_fourcc.h"]\n'
        self.assertEqual(native_nil_config(original),
                         'includes = ["nv_device_info.h", "util/format/u_format.h"]\n')
        with self.assertRaises(ValueError):
            native_nil_config('includes = []\n')


if __name__ == '__main__':
    unittest.main()
