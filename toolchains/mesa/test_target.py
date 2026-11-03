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


if __name__ == '__main__':
    unittest.main()
