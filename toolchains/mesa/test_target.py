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


if __name__ == '__main__':
    unittest.main()
