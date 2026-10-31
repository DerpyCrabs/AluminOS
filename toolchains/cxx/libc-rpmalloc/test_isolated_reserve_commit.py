"""Pure plan/ownership and actual archive negative controls; no guest claims."""
import hashlib
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('isolated_reserve', HERE/'isolated-reserve-commit.py')
recipe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(recipe)


class IsolatedReserveControls(unittest.TestCase):
    def test_assigned_machine_architecture_and_fresh_ignored_output_only(self):
        project = HERE.parents[2]
        with tempfile.TemporaryDirectory(dir=project/'target', prefix='reserve-admission-') as directory:
            output = Path(directory)/'new'
            recipe.admit('spark-13c3', 'aarch64', project, output)
            for host, architecture, root, dest in [
                ('spark-a862', 'aarch64', project, output),
                ('spark-13c3', 'x86_64', project, output),
                ('spark-13c3', 'aarch64', Path('/home/crab/Projects/AluminOS'), output),
                ('spark-13c3', 'aarch64', project, project/'source-output'),
                ('spark-13c3', 'aarch64', project, Path(directory)),
            ]:
                with self.assertRaises(ValueError):
                    recipe.admit(host, architecture, root, dest)

    def record(self, member='rpmalloc-native.o'):
        return dict(argv=['/parent/work/host/usr/lib/llvm-19/bin/clang++',
                          '-I../../native-source/mlibc', '--target=aarch64-unknown-aluminos',
                          '--sysroot=/parent/work/sysroots/aarch64', '-DENABLE_DECOMMIT=0',
                          '-mno-strict-align', '-O2', '-MF', '/old/native.d',
                          '-c', '/old/native.c', '-o', '/old/'+member],
                    cwd='/parent/work/build/aarch64-libc')

    def test_flags_preserved_and_all_writes_are_owned(self):
        argv, cwd = recipe.plan(self.record(), Path('/sdk'), Path('/source/native.c'),
                                Path('/owned/output'), Path('/project'), headers=Path('/owned/prepared'))
        self.assertEqual(cwd, '/owned/output')
        self.assertEqual(argv[0], '/sdk/host/usr/lib/llvm-19/bin/clang++')
        for flag in ['--target=aarch64-unknown-aluminos', '--sysroot=/sdk/sysroots/aarch64',
                     '-mno-strict-align', '-O2', '-DENABLE_DECOMMIT=1',
                     '-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1', '-I/sdk/native-source/mlibc',
                     '-I/owned/prepared']:
            self.assertIn(flag, argv)
        for flag, value in [('-o', '/owned/output/rpmalloc-native.o'),
                            ('-MF', '/owned/output/rpmalloc-native.o.d'), ('-c', '/source/native.c')]:
            self.assertEqual(argv[argv.index(flag)+1], value)
        self.assertNotIn('-DENABLE_DECOMMIT=0', argv)
        for wrong in [self.record('other.o'), self.record()]:
            if wrong['argv'][-1].endswith('rpmalloc-native.o'):
                wrong['argv'].append('-DENABLE_DECOMMIT=0')
            with self.assertRaises(ValueError):
                recipe.plan(wrong, Path('/sdk'), Path('/source'), Path('/owned'), Path('/project'))

    def test_exact_two_member_delta_rejects_deleted_extra_or_unchanged(self):
        old = {name:'old' for name in recipe.MEMBERS|{'unchanged.o'}}
        new = dict(old, **{name:'new' for name in recipe.MEMBERS})
        recipe.verify_member_delta(old, new)
        for wrong in [old, {key:value for key,value in new.items() if key != 'unchanged.o'},
                      dict(new, **{'extra.o':'new'}), dict(new, **{'unchanged.o':'new'}),
                      dict(reversed(list(new.items())))]:
            with self.assertRaises(ValueError):
                recipe.verify_member_delta(old, wrong)

    def test_real_archive_hashes_and_duplicate_names(self):
        project = HERE.parents[2]
        with tempfile.TemporaryDirectory(dir=project/'target', prefix='reserve-archive-') as directory:
            directory = Path(directory)
            for name in ('a', 'b'):
                (directory/name).mkdir()
                (directory/name/'member.o').write_bytes(name.encode())
            archive = directory/'members.a'
            subprocess.run(['ar', 'qD', str(archive), str(directory/'a/member.o')], check=True, capture_output=True)
            self.assertEqual(recipe.member_hashes(archive), {'member.o':hashlib.sha256(b'a').hexdigest()})
            subprocess.run(['ar', 'qD', str(archive), str(directory/'b/member.o')], check=True, capture_output=True)
            with self.assertRaises(ValueError):
                recipe.member_hashes(archive)


if __name__ == '__main__':
    unittest.main()
