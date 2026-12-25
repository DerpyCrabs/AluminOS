#!/usr/bin/env python3
"""Policy regression tests: isolated fixtures, no builds or QEMU required."""
import json
import shutil
import tomllib
import pathlib
import subprocess
import sys
import tempfile
import unittest

CHECK = pathlib.Path(__file__).with_name('arch-check.py').resolve()
EXCLUDED_ROOTS = ('.git', 'target', '__pycache__', '.venv', 'artifacts', '.cache')
DEPENDENCY_TABLES = ('dependencies', 'dev-dependencies', 'build-dependencies',
                     'target.aarch64.dependencies', 'target.aarch64.dev-dependencies',
                     'target.aarch64.build-dependencies')


class PolicyTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = pathlib.Path(self.tmp.name)
        self.put('arch/layers.toml', '''version = 1
current_milestone = "M0"
host_paths = ["xtask", "scripts", "kernel/build.rs"]
[[layer]]
path = "kernel"
allow = []
''')
        self.put('unsafe_budget.toml', 'version = 1\n[budget]\n"kernel/src/lib.rs" = 0\n')
        self.put('HACKS.md', '```json\n{"version":1,"hacks":[]}\n```\n')
        self.put('kernel/Cargo.toml', '[package]\nname = "kernel"\nversion = "0.1.0"\n')
        self.put('kernel/src/lib.rs', '#[cfg(test)] mod tests {}\n')

    def put(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def run_check(self):
        return subprocess.run([sys.executable, str(CHECK), '--root', str(self.root)],
                              text=True, capture_output=True)

    def rejects(self, message):
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stdout + result.stderr)

    def test_valid_and_cfg_test(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_arch_cfg_violation(self):
        self.put('kernel/src/lib.rs', '#[cfg(target_arch = "aarch64")] fn f() {}')
        self.rejects('architecture')

    def test_assembly_violation(self):
        self.put('kernel/src/lib.rs', 'fn f() { core::arch::asm!("nop"); }')
        self.rejects('assembly')

    def test_expired_hack(self):
        self.put('HACKS.md', '```json\n{"version":1,"hacks":[{"id":"H1","what":"x","why":"y","invariants":["I3"],"expires":"M0","removal":"fix","adr":"adr/1.md"}]}\n```')
        self.put('adr/1.md', 'Status: PROPOSED')
        self.rejects('expired')

    def test_milestone_transition_expires_hack(self):
        path = self.root / 'arch/layers.toml'
        path.write_text(path.read_text().replace('"M0"', '"M1"'))
        self.put('HACKS.md', '```json\n{"version":1,"hacks":[{"id":"H1","what":"x","why":"y","invariants":["I3"],"expires":"M1","removal":"fix","adr":"adr/1.md"}]}\n```')
        self.put('adr/1.md', 'Status: PROPOSED')
        self.rejects('expired')

    def test_unsafe_budget(self):
        self.put('kernel/src/lib.rs', 'unsafe fn f() {}')
        self.rejects('unsafe budget')

    def test_new_source_defaults_to_zero_budget(self):
        self.put('kernel/src/new.rs', 'fn f() {}')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.put('kernel/src/new.rs', 'unsafe fn f() {}')
        self.rejects('unsafe budget exceeded: 1 > 0')

    def test_comments_and_strings_not_unsafe(self):
        self.put('kernel/src/lib.rs', '/* unsafe /* unsafe */ unsafe */\n// unsafe\nconst S: &str = r#"unsafe"#;')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_posix_identifier(self):
        self.put('kernel/src/lib.rs', 'fn ioctl() {}')
        self.rejects('POSIX')

    def test_reverse_personality_dependency(self):
        self.put('kernel/Cargo.toml', '[package]\nname="kernel"\nversion="0.1.0"\n[dependencies]\ncompat={path="../personality/posix"}\n')
        self.rejects('layer dependency')

    def test_renamed_serialization_dependency(self):
        self.put('kernel/Cargo.toml', '[package]\nname="kernel"\nversion="0.1.0"\n[target.aarch64.dependencies]\ncodec={package="serde",version="1"}\n')
        self.rejects('serialization')

    def inherited_dependency(self, workspace_spec, message):
        p = self.root / 'arch/layers.toml'
        p.write_text(p.read_text().replace('allow = []', 'allow = ["limine"]'))
        self.put('Cargo.toml', '[workspace]\nmembers=["kernel"]\n'
                 '[workspace.dependencies]\nlimine=' + workspace_spec + '\n')
        for table in DEPENDENCY_TABLES:
            with self.subTest(table=table):
                self.put('kernel/Cargo.toml', '[package]\nname="kernel"\nversion="0.1.0"\n'
                         f'[{table}]\nlimine={{workspace=true}}\n')
                self.rejects(message)

    def test_inherited_renamed_serialization_allowed_alias(self):
        self.inherited_dependency('{package="serde",version="1"}', 'serialization')

    def test_inherited_personality_path_allowed_alias(self):
        self.inherited_dependency('{path="personality/posix"}', 'layer dependency personality/posix')

    def test_workspace_dependency_with_allowed_local_path(self):
        p = self.root / 'arch/layers.toml'
        p.write_text(p.read_text().replace('allow = []', 'allow = ["arch/aarch64"]'))
        self.put('kernel/Cargo.toml', '[package]\nname="kernel"\nversion="0.1.0"\n'
                 '[dependencies]\nlimine={workspace=true,path="../arch/aarch64"}\n')
        self.rejects('unknown workspace dependency limine')
        self.put('Cargo.toml', '[workspace.dependencies]\nlimine="1"\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def nested_source(self, source, message, budget=None):
        for directory in EXCLUDED_ROOTS:
            with self.subTest(directory=directory):
                rel = f'kernel/src/{directory}/mod.rs'
                self.put(rel, source)
                self.put('kernel/src/lib.rs', f'#[path="{directory}/mod.rs"] mod nested;\n')
                self.put('unsafe_budget.toml', 'version=1\n[budget]\n"kernel/src/lib.rs"=0\n'
                         + (f'"{rel}"={budget}\n' if budget is not None else ''))
                self.rejects(f'{rel}: {message}')
                (self.root / rel).unlink()

    def test_standalone_cargo_generated_output_is_not_source(self):
        self.put('kernel/target/CACHEDIR.TAG', 'Signature: 8a477f597d28d172789f06886806bc55\n')
        self.put('kernel/target/debug/build/probe/out/probe.rs', 'unsafe fn generated() { asm!("nop"); }')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        (self.root/'kernel/target/CACHEDIR.TAG').unlink()
        self.rejects('kernel/target/debug/build/probe/out/probe.rs:')

    def test_nested_output_names_require_budget(self):
        self.nested_source('unsafe fn f() {}', 'unsafe budget exceeded')

    def test_nested_output_names_architecture_checked(self):
        self.nested_source('#[cfg(target_arch="aarch64")] fn f() {}',
                           'architecture dispatch', budget=0)

    def test_nested_output_names_posix_checked(self):
        self.nested_source('fn ioctl() {}', 'POSIX identifier', budget=0)

    def test_nested_output_names_unsafe_checked(self):
        self.nested_source('unsafe fn f() {}', 'unsafe budget exceeded', budget=0)

    def test_nested_output_names_crates_require_layer(self):
        for directory in EXCLUDED_ROOTS:
            with self.subTest(directory=directory):
                rel = f'components/{directory}/hidden/Cargo.toml'
                self.put(rel, '[package]\nname="hidden"\nversion="0.1.0"\n')
                self.rejects(f'{rel}: unregistered layer')
                (self.root / rel).unlink()

    def test_nested_output_names_valid_source_allowed(self):
        for directory in EXCLUDED_ROOTS:
            rel = f'kernel/src/{directory}/mod.rs'
            self.put(rel, 'fn f() {}')
            p = self.root / 'unsafe_budget.toml'
            p.write_text(p.read_text() + f'"{rel}"=0\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_known_root_output_remains_excluded(self):
        for directory in EXCLUDED_ROOTS:
            self.put(f'{directory}/generated/lib.rs', 'unsafe fn ioctl() {}')
            self.put(f'{directory}/generated/Cargo.toml', '[package]\nname="generated"\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_unregistered_vendor(self):
        self.put('kernel/vendor/foreign.c', 'void f(void) {}')
        self.rejects('unregistered vendor')

    def test_arch_code_allowed_with_explicit_budget(self):
        self.put('arch/aarch64/mod.rs', 'fn f() { core::arch::asm!("nop"); }')
        p = self.root / 'unsafe_budget.toml'
        p.write_text(p.read_text() + '"arch/aarch64/mod.rs" = 0\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_registered_vendor_requires_provenance(self):
        p = self.root / 'arch/layers.toml'
        p.write_text(p.read_text() + '\n[[vendor]]\npath="kernel/vendor/upstream"\nprovenance="kernel/vendor/README.md"\nupstream="https://example.org/upstream"\nrevision="' + 'a' * 40 + '"\nlicense="kernel/vendor/upstream/LICENSE"\n')
        self.put('kernel/vendor/README.md', 'Missing pinned provenance')
        self.put('kernel/vendor/upstream/LICENSE', 'fixture license')
        self.put('kernel/vendor/upstream/source.c', 'void f(void) {}')
        self.rejects('provenance')

    def test_budget_is_ceiling_not_required_usage(self):
        self.put('unsafe_budget.toml', 'version=1\n[budget]\n"kernel/src/lib.rs"=1\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_malformed_ledger(self):
        self.put('HACKS.md', 'not a machine readable ledger')
        self.rejects('policy configuration')

    def test_derpl_trust_budget(self):
        self.put('kernel/derpl/demo/lib.derp', 'fn ok() -> usize { return 1; }\n')
        self.put('kernel/derpl/demo/tests.derp', 'fn t() { trust(RawPtr) {} }\n')
        self.put('kernel/derpl/demo/compile_fail/bad.derp', 'fn bad() { trust(RawPtr) {} }\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.put('kernel/derpl/demo/lib.derp', '// trust(RawPtr)\nfn ok() { let s = "trust(Ffi)"; }\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.put('kernel/derpl/demo/lib.derp', 'fn ok() { trust(RawPtr) {} }\n')
        self.rejects('DerpL trust budget exceeded: 1 > 0')
        p = self.root / 'unsafe_budget.toml'
        p.write_text(p.read_text() + '\n[derpl_trust]\n"kernel/derpl/demo/lib.derp" = 1\n')
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        (self.root / 'kernel/derpl/demo/lib.derp').unlink()
        self.rejects('stale DerpL trust budget entry')



class Ext4PolicyTests(unittest.TestCase):
    """Real port/config subset, independent of unrelated repository violations."""
    put = PolicyTests.put
    run_check = PolicyTests.run_check
    rejects = PolicyTests.rejects

    def setUp(self):
        PolicyTests.setUp(self)
        repository = CHECK.parent.parent
        policy = tomllib.loads((repository / 'arch/layers.toml').read_text())
        paths = ('services/ext4', 'drivers/block')
        for path in paths:
            shutil.copytree(repository / path, self.root / path)
        layers = [layer for layer in policy['layer'] if layer['path'] in (*paths, 'kernel')]
        self.put('arch/layers.toml', 'version=1\ncurrent_milestone="M0"\nhost_paths=[]\n' +
                 ''.join('[[layer]]\npath=' + json.dumps(layer['path']) + '\nallow=' + json.dumps(layer['allow']) + '\n' for layer in layers))
        budget_data = tomllib.loads((repository / 'unsafe_budget.toml').read_text())
        budget = budget_data['budget']
        derpl_trust = budget_data.get('derpl_trust', {})
        self.put('unsafe_budget.toml', 'version=1\n[budget]\n"kernel/src/lib.rs"=0\n' +
                 ''.join(json.dumps(path) + '=' + str(limit) + '\n' for path, limit in budget.items()
                         if any(path.startswith(prefix + '/') for prefix in paths)) +
                 '\n[derpl_trust]\n' +
                 ''.join(json.dumps(path) + '=' + str(limit) + '\n' for path, limit in derpl_trust.items()
                         if any(path.startswith(prefix + '/') for prefix in paths)))
        self.put('kernel/Cargo.toml', '[package]\nname="kernel"\nversion="0.1.0"\n[dependencies]\nport={path="../services/ext4"}\n')

    def test_ext4_real_sources_have_registered_boundaries(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_ext4_cannot_depend_on_kernel_or_personality(self):
        path = self.root / 'services/ext4/Cargo.toml'
        original = path.read_text()
        for dependency in ('kernel', 'personality/libc/runtime'):
            with self.subTest(dependency=dependency):
                path.write_text(original + '\nforbidden={path="../../' + dependency + '"}\n')
                self.rejects('services/ext4/Cargo.toml: forbidden layer dependency ' + dependency)

    def test_ext4_control_plane_cannot_gain_raw_pointer_operations(self):
        path = self.root / 'services/ext4/src/mailbox.rs'
        path.write_text(path.read_text() + '\nunsafe fn bypass() {}\n')
        self.rejects('services/ext4/src/mailbox.rs: unsafe budget exceeded')

    def test_ext4_port_does_not_bypass_architecture_rules(self):
        path = self.root / 'services/ext4/src/inode.rs'
        path.write_text(path.read_text() + '\n#[cfg(target_arch="aarch64")] fn bypass() {}\n')
        self.rejects('services/ext4/src/inode.rs: architecture dispatch')

if __name__ == '__main__':
    unittest.main()
