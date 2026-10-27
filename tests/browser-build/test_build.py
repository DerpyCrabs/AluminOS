"""Build-script contract tests; synthetic files test wiring, not native linking."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class BuildContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.temp.name)
        cls.program = cls.root / 'kernel-build'
        subprocess.run(['rustc', '--edition=2024', str(ROOT / 'kernel/build.rs'), '-o', str(cls.program)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def invoke(self, browser):
        directory = Path(tempfile.mkdtemp(dir=self.root))
        inputs = directory / 'inputs'
        inputs.mkdir()
        count = 76 if browser else 12
        names = [f'libfixture{i}.a' for i in range(count)] + ['allocator-bridge.o']
        for name in names:
            (inputs / name).write_bytes(b'contract fixture, not an archive')
        (inputs / 'link-inputs.txt').write_text('\n'.join(names) + '\n')
        resource = b'authentic input identity is tested separately by the provisioner'
        (inputs / 'resources.tar').write_bytes(resource)
        (inputs / 'resources.tar').chmod(0o444)
        env = {k: v for k, v in os.environ.items() if not k.startswith('CARGO_FEATURE_') and k not in ('ALUMINOS_CXX_INPUTS', 'ALUMINOS_BROWSER_INPUTS')}
        env.update(TARGET='x86_64-unknown-none', OUT_DIR=str(directory), CARGO_MANIFEST_DIR=str(ROOT / 'kernel'), CARGO_FEATURE_TEST_CXX='1')
        if browser:
            env.update(CARGO_FEATURE_TEST_BROWSER='1', ALUMINOS_BROWSER_INPUTS=str(inputs))
        else:
            env['ALUMINOS_CXX_INPUTS'] = str(inputs)
        result = subprocess.run([str(self.program)], env=env, text=True, capture_output=True)
        if result.returncode == 0:
            # Cargo may rerun the same build script with the same OUT_DIR.
            result = subprocess.run([str(self.program)], env=env, text=True, capture_output=True)
        return result, directory, inputs, resource

    def test_browser_roots_and_resource_retention(self):
        result, directory, inputs, resource = self.invoke(True)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertIn('cargo:rustc-link-arg=--undefined=aluminos_browser_entry_v1_start', lines)
        self.assertIn('cargo:rustc-link-arg=--undefined=aluminos_libc_thread_enter_v1', lines)
        self.assertNotIn('cargo:rustc-link-arg=--undefined=aluminos_native_entry_v1', lines)
        start = lines.index('cargo:rustc-link-arg=--start-group')
        end = lines.index('cargo:rustc-link-arg=--end-group')
        self.assertEqual(end - start - 1, 76)
        self.assertEqual(lines[end + 1], f'cargo:rustc-link-arg={inputs}/allocator-bridge.o')
        self.assertEqual((directory / 'browser-resources.tar').read_bytes(), resource)

    def test_resource_token_matches_owned_image(self):
        result, directory, _, resource = self.invoke(True)
        self.assertEqual(result.returncode, 0, result.stderr)
        wrapper = directory / 'resource-test.rs'
        wrapper.write_text(f'''#[path = "{ROOT / 'kernel/src/browser_resources.rs'}"] mod resources;
fn main() {{
    let expected = include_bytes!("browser-resources.tar");
    let token = resources::authenticate(expected).expect("exact resource module");
    assert_eq!(token.bytes(), expected);
    assert!(resources::authenticate(b"changed").is_none());
    assert!(resources::authenticate(&expected[..expected.len()-1]).is_none());
}}
''')
        program = directory / 'resource-test'
        env = dict(os.environ, OUT_DIR=str(directory))
        subprocess.run(['rustc', '--edition=2024', str(wrapper), '-o', str(program)], env=env, check=True)
        subprocess.run([str(program)], check=True)

    def test_existing_cxx_group_unchanged(self):
        result, directory, inputs, _ = self.invoke(False)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertIn('cargo:rustc-link-arg=--undefined=aluminos_native_entry_v1', lines)
        start = lines.index('cargo:rustc-link-arg=--start-group')
        end = lines.index('cargo:rustc-link-arg=--end-group')
        self.assertEqual(end - start - 1, 12)
        self.assertEqual(lines[end + 1], f'cargo:rustc-link-arg={inputs}/allocator-bridge.o')
        self.assertFalse((directory / 'browser-resources.tar').exists())


if __name__ == '__main__':
    unittest.main()
