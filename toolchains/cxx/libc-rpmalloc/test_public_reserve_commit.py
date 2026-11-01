"""Actual public compile-loop flags and native callback contracts; no guest claim."""
import ast
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[2]
BUILDER = HERE.parent/'os-runtime-profile/build-trial.py'


def public_commands(source, with_provenance=False):
    tree = ast.parse(source)
    loops = [node for node in ast.walk(tree) if isinstance(node, ast.For)
             and isinstance(node.target, ast.Tuple)
             and [getattr(item, 'id', None) for item in node.target.elts] == ['name', 'src', 'is_c']
             and isinstance(node.iter, ast.List) and len(node.iter.elts) == 5
             and node.iter.elts[-1].elts[0].value == 'initialize']
    assert len(loops) == 1
    calls = []
    namespace = dict(rp_root=Path('/prepared/rpmalloc'), recipe=Path('/recipe'),
                     project=PROJECT,
                     macros={'PORT_MACRO':'1'}, objects=Path('/objects'), bundle=Path('/bundle'),
                     libdb=Path('/libdb'), tools=Path('/tools'), changes=[], sha=lambda path:'source-digest',
                     compile_file=lambda *args, **kwargs:calls.append((args, kwargs)), run=lambda argv:None)
    exec(compile(ast.Module(body=loops, type_ignores=[]), str(BUILDER), 'exec'), namespace)
    commands = {args[3].name:dict(extra=(), **kwargs) if 'extra' not in kwargs else kwargs for args, kwargs in calls}
    return (commands, namespace['changes']) if with_provenance else commands


class PublicCompileContract(unittest.TestCase):
    def setUp(self):
        self.commands = public_commands(BUILDER.read_text())

    def test_only_two_core_members_enable_reserve_commit(self):
        self.assertEqual(len(self.commands), 5)
        for name in ('rpmalloc', 'native'):
            flags = self.commands['rpmalloc-'+name+'.o']['trailing']
            self.assertEqual(flags.count('-DENABLE_DECOMMIT=1'), 1)
            self.assertEqual(flags.count('-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1'), 1)
            self.assertNotIn('-DENABLE_DECOMMIT=0', flags)

    def test_other_member_commands_preserve_original_flags(self):
        original_c = ['-x','c','-std=c11','-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0',
                      '-DENABLE_STATISTICS=0','-DENABLE_DECOMMIT=0','-DNDEBUG']
        include = ['-I/prepared/rpmalloc']
        self.assertEqual(self.commands['rpmalloc-aligned.o'], dict(extra=(), trailing=include+original_c, language_c=True))
        for name in ('bootstrap-services', 'initialize'):
            self.assertEqual(self.commands['rpmalloc-'+name+'.o'], dict(extra=(), trailing=include, language_c=False))

    def test_core_unrelated_flags_and_bootstrap_macros_preserved(self):
        common = ['-I/prepared/rpmalloc','-x','c','-std=c11','-DENABLE_OVERRIDE=0',
                  '-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-DENABLE_DECOMMIT=1',
                  '-DNDEBUG','-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1']
        extra = ['-I'+str(PROJECT/'personality/libc/include')]
        self.assertEqual(self.commands['rpmalloc-native.o'], dict(extra=extra, trailing=common, language_c=True))
        self.assertEqual(self.commands['rpmalloc-rpmalloc.o'], dict(extra=extra, trailing=common+['-DPORT_MACRO=1'], language_c=True))

    def test_core_header_override_precedes_inherited_sdk_flags(self):
        tree = ast.parse(BUILDER.read_text())
        function, = [node for node in ast.walk(tree) if isinstance(node, ast.FunctionDef) and node.name == 'compile_file']
        commands = []
        # Execute the actual command composer with a minimal original C++ DB row.
        import tempfile
        with tempfile.TemporaryDirectory(dir=PROJECT/'target', prefix='public-compile-') as directory:
            database = Path(directory)/'commands.json'
            database.write_text(json.dumps([dict(file='/original/options/internal/generic/allocator.cpp',
                directory='/original/build', arguments=['/cc', '-march=armv8-a', '-mno-strict-align',
                    '-I/stale-sdk', '-std=c++23', '-c', '/original/options/internal/generic/allocator.cpp', '-o', '/old.o'])]))
            namespace = dict(Path=Path, json=json, descriptor={'compiler_sha256':'compiler'}, sha=lambda path:'compiler',
                arm_isa='armv8-a', replacement_flags=[], recipe=Path('/recipe'),
                run=lambda argv,cwd:commands.append(argv))
            exec(compile(ast.Module(body=[function], type_ignores=[]), str(BUILDER), 'exec'), namespace)
            for name, kwargs in self.commands.items():
                namespace['compile_file'](database, '/options/internal/generic/allocator.cpp', Path('/source'), Path('/'+name), **kwargs)
        for name, command in zip(self.commands, commands):
            include = '-I'+str(PROJECT/'personality/libc/include')
            if name in ('rpmalloc-rpmalloc.o', 'rpmalloc-native.o'):
                self.assertIn(include, command)
                self.assertLess(command.index(include), command.index('-I/stale-sdk'))
            else:
                self.assertNotIn(include, command)

    def test_only_core_provenance_records_pin_resolved_runtime_header(self):
        _, changes = public_commands(BUILDER.read_text(), with_provenance=True)
        pins = {row['member']:row for row in changes if 'runtime_header_sha256' in row}
        self.assertEqual(set(pins), {'rpmalloc-rpmalloc.o', 'rpmalloc-native.o'})
        for row in pins.values():
            self.assertEqual(row['runtime_header'], str((PROJECT/'personality/libc/include/aluminos/runtime-v1.h').resolve(strict=True)))
            self.assertEqual(row['runtime_header_sha256'], 'source-digest')


class NativeCallbackContract(unittest.TestCase):
    def test_actual_native_source_eager_and_reserve_callbacks(self):
        settings = [os.environ.get(key) for key in ('ALUMINOS_TEST_CC', 'ALUMINOS_TEST_RPMALLOC_HEADER', 'ALUMINOS_TEST_OUTPUT')]
        if not all(settings):
            self.skipTest('Set explicit pinned ARM compiler, prepared header and fresh ignored output for callback execution')
        compiler, header, output = map(Path, settings)
        digest = lambda path:hashlib.sha256(path.read_bytes()).hexdigest()
        self.assertEqual(digest(compiler), '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1')
        self.assertEqual(digest(header), 'a0f3b7ec6fdad9f92d7ea49e5acecaf32fccdbd10a6b8f4d76ad17556dcf6279')
        output = output.resolve()
        self.assertTrue(output.is_relative_to(PROJECT/'target') or output.is_relative_to(PROJECT/'artifacts'))
        output.mkdir()  # Never overwrite a prior run.
        include = output/'include'
        (include/'aluminos').mkdir(parents=True)
        runtime = PROJECT/'personality/libc/include/aluminos/runtime-v1.h'
        shutil.copyfile(runtime, include/'aluminos/runtime-v1.h')
        shutil.copyfile(header, include/'rpmalloc.h')
        results = []
        for reserve in (0, 1):
            with self.subTest(reserve=reserve):
                name = 'reserve' if reserve else 'eager'
                command = [str(compiler), '--driver-mode=gcc', '-target', 'aarch64-linux-gnu', '-x', 'c',
                           '-std=c11', '-D_GNU_SOURCE', '-DALUMINOS_RPMALLOC_RESERVE_COMMIT='+str(reserve),
                           '-DEXPECT_RESERVE='+str(reserve), '-I'+str(include), '-O0', '-g',
                           str(HERE/'native.c'), str(HERE/'fixtures/native_callbacks.c'), '-o', str(output/name)]
                (output/(name+'-command.json')).write_text(json.dumps(command, indent=2)+'\n')
                built = subprocess.run(command, capture_output=True, timeout=60)
                (output/(name+'-build.stdout')).write_bytes(built.stdout)
                (output/(name+'-build.stderr')).write_bytes(built.stderr)
                self.assertEqual(built.returncode, 0, built.stderr.decode(errors='replace'))
                actual = subprocess.run([str(output/name)], capture_output=True, timeout=10)
                (output/(name+'.stdout')).write_bytes(actual.stdout)
                (output/(name+'.stderr')).write_bytes(actual.stderr)
                self.assertEqual(actual.returncode, 0, actual.stderr.decode(errors='replace'))
                results.append(json.loads(actual.stdout))
        (output/'result.json').write_text(json.dumps(dict(results=results,
            inputs={str(path):digest(path) for path in (compiler, header, runtime, HERE/'native.c', HERE/'fixtures/native_callbacks.c')},
            scope='Mock typed services; callback contract only, no guest or physical-memory measurement'), indent=2)+'\n')


if __name__ == '__main__':
    unittest.main()
