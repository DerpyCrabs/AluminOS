"""x86 ABI/manifest controls plus shared duplicate-occurrence regressions."""
import importlib.util
import json
from unittest.mock import patch
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('x86_context_package_test', HERE/'package.py')
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)
shared_spec = importlib.util.spec_from_file_location('x86_context_duplicate_controls', HERE.parent/'gc-root-diagnostic/test_context_package.py')
shared = importlib.util.module_from_spec(shared_spec)
shared_spec.loader.exec_module(shared)
ArchiveOccurrences = shared.ArchiveOccurrences


class X86Context(unittest.TestCase):
    def test_freeze_manifest_evidence_and_reuses_unchanged_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary); candidate = root/'candidate'; candidate.mkdir()
            (candidate/'evidence').mkdir(); (candidate/'evidence/proof.json').write_text('proof')
            (candidate/'descriptor.json').write_text('descriptor')
            (candidate/'code.a').write_bytes(b'code'); (candidate/'resources.tar').write_bytes(b'resources')
            rows = [dict(name=name, kind=kind, sha256=package.sha(candidate/name)) for name,kind in [('code.a','archive'),('resources.tar','resources')]]
            out = root/'frozen'
            with patch.object(package, 'verify', return_value=dict(inputs=rows)):
                package.freeze(candidate, 'pin', out)
                self.assertEqual(json.loads((out/'inputs-manifest.json').read_text()), rows)
                self.assertEqual((out/'link-inputs.txt').read_text(), 'code.a\n')
                self.assertEqual((out/'x86-context-evidence/proof.json').read_text(), 'proof')
                self.assertFalse(json.loads((out/'provenance.json').read_text())['accepted'])
                self.assertEqual((out/'code.a').stat().st_mode & 0o222, 0)
                before = {p.relative_to(out): p.stat().st_mtime_ns for p in out.rglob('*') if p.is_file()}
                package.freeze(candidate, 'pin', out)
                self.assertEqual(before, {p.relative_to(out): p.stat().st_mtime_ns for p in out.rglob('*') if p.is_file()})
                with self.assertRaises(ValueError): package.freeze(candidate, 'pin', candidate/'nested')
            for path in out.rglob('*'):
                if path.is_dir(): path.chmod(0o755)
            out.chmod(0o755)

    def test_closed_regular_file_set(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/'descriptor.json').write_text('metadata')
            (root/'payload.a').write_bytes(b'payload')
            descriptor = dict(evidence={}, inputs=[dict(name='payload.a', sha256=package.sha(root/'payload.a'))])
            package.closed_files(root, descriptor)
            (root/'extra').write_bytes(b'extra')
            with self.assertRaises(ValueError): package.closed_files(root, descriptor)
            (root/'extra').unlink()
            (root/'payload.a').rename(root/'actual.a')
            (root/'payload.a').symlink_to(root/'actual.a')
            with self.assertRaises(ValueError): package.closed_files(root, descriptor)

    def test_actual_x86_command_admission(self):
        source = Path('/source/Libraries/LibJS/Runtime/ExecutionContext.cpp')
        compiler = Path('/sdk/clang++')
        args = [str(compiler), '--target=x86_64-unknown-aluminos', '-mno-red-zone', '-mcmodel=kernel', '-c', str(source), '-o', 'old.o']
        def admit(argv):
            return package.prepare.actual_command([dict(file=str(source), command=package.prepare.shlex.join(argv), directory='/build')], source, compiler)
        self.assertEqual(admit(args)[1], args)
        for mutation in (args+['-mtp=el1'], [a.replace('x86_64-unknown-aluminos', 'aarch64-unknown-aluminos') for a in args], args+['-MF', '/shared/headers.d'], args+['-c', '/other.cpp']):
            with self.assertRaises(ValueError): admit(mutation)

    def test_only_js_input_can_change_and_order_is_exact(self):
        before = [dict(name=n, kind='archive', sha256='old') for n in ('liblagom-web.a', 'liblagom-js.a', 'allocator-bridge.o', 'resources.tar')]
        after = [dict(row) for row in before]
        after[1]['sha256'] = 'new'
        package.validate_inputs(before, after)
        for rows in (list(reversed(after)), after[:-1], before):
            with self.assertRaises(ValueError): package.validate_inputs(before, rows)
        after[2]['sha256'] = 'bad'
        with self.assertRaises(ValueError): package.validate_inputs(before, after)

    def test_header_preimage_fail_closed(self):
        with self.assertRaises(ValueError): package.prepare.context.transform('other constructor')


if __name__ == '__main__': unittest.main()
