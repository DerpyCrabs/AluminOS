"""Execute the actual public allocator route with bounded typed host backing.

The production source is unchanged. Only the objects' TLS
register changes from EL1 to EL0 to run under the ARM host OS; no guest claim.
"""
import ast
import hashlib
import json
import os
from pathlib import Path
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[2]


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


class PublicRuntime(unittest.TestCase):
    def test_real_allocator_pressure_and_fallible_commit(self):
        build = os.environ.get('ALUMINOS_TEST_PUBLIC_BUILD')
        output = os.environ.get('ALUMINOS_TEST_OUTPUT')
        if not build or not output:
            self.skipTest('explicit authenticated public-object build and fresh ignored output required')
        build, output = Path(build).resolve(strict=True), Path(output).resolve()
        self.assertTrue(output.is_relative_to(PROJECT/'target') or output.is_relative_to(PROJECT/'artifacts'))
        self.assertEqual(sha(build/'verification-final.json'), 'a6135c39a2238f1ae3528328f846d5c2cc27d297bb814d75b2e2464152993c50')
        receipt = json.loads((build/'verification-final.json').read_text())
        for name, digest in receipt['files'].items():
            self.assertEqual(sha(build/name), digest, name)
        result = json.loads((build/'build-result.json').read_text())
        records = result['commands']
        self.assertEqual(len(records), 2)
        for record in records:
            for name, digest in record['dependencies'].items():
                self.assertEqual(sha(name), digest, name)
        compiler = Path(records[0]['argv'][0])
        self.assertEqual(sha(compiler), result['compiler_sha256'])
        output.mkdir()  # Never replace an earlier run.
        env = dict(os.environ, LD_LIBRARY_PATH=str(compiler.parents[2]/'aarch64-linux-gnu'))
        commands = []

        def run(name, argv, cwd=output):
            record = dict(argv=list(map(str, argv)), cwd=str(cwd))
            commands.append(record)
            (output/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
            completed = subprocess.run(record['argv'], cwd=cwd, env=env, capture_output=True, timeout=60)
            (output/(name+'.stdout')).write_bytes(completed.stdout)
            (output/(name+'.stderr')).write_bytes(completed.stderr)
            record['exit'] = completed.returncode
            (output/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
            self.assertEqual(completed.returncode, 0, completed.stderr.decode(errors='replace'))
            return completed.stdout

        header = next(Path(name).parent for name in records[0]['dependencies'] if name.endswith('/rpmalloc.h'))
        fixture = HERE/'fixtures/public_runtime.c'
        run('fixture', [compiler, '--driver-mode=gcc', '-target', 'aarch64-linux-gnu', '-std=c11', '-O1', '-g',
                        '-I'+str(PROJECT/'personality/libc/include'), '-I'+str(header), '-c', fixture, '-o', output/'fixture.o'])
        # Compile the actual public inline facade body from its production transform.
        transform = HERE.parent/'libc-rpmalloc-replacement/prepare.py'
        body, = [ast.literal_eval(node.value) for node in ast.walk(ast.parse(transform.read_text()))
                 if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == 'new' for t in node.targets)]
        bridge = output/'public-bridge.cpp'
        bridge.write_text('#include <errno.h>\nextern "C" thread_local int __mlibc_errno;\n#undef errno\n#define errno __mlibc_errno\n'+body+
            '\nextern "C" void* public_allocate(size_t n){return MemoryAllocator{}.allocate(n);}'
            '\nextern "C" void* public_reallocate(void*p,size_t n){return MemoryAllocator{}.reallocate(p,n);}'
            '\nextern "C" void public_free(void*p){MemoryAllocator{}.free(p); }\n')
        run('bridge', [compiler, '-target', 'aarch64-linux-gnu', '-std=c++23', '-O1', '-g', '-I'+str(header), '-c', bridge, '-o', output/'bridge.o'])
        run('aligned', [compiler, '--driver-mode=gcc', '-target', 'aarch64-linux-gnu', '-std=c11', '-O1', '-g',
                        '-I'+str(header), '-c', HERE.parent/'libc-rpmalloc-replacement/aligned.c', '-o', output/'aligned.o'])
        outcomes = []
        for reserve in (False, True):
            prefix = 'reserve' if reserve else 'eager'
            objects = []
            for index, original in enumerate(records):
                source_object = Path(original['argv'][-1])
                self.assertEqual(sha(source_object), original['object_sha256'])
                obj = output/(prefix+'-'+source_object.name)
                argv = original['argv'][:]
                self.assertEqual(argv.count('-mtp=el1'), 1)
                argv[argv.index('-mtp=el1')] = '-mtp=el0'
                argv[argv.index('-o')+1] = str(obj)
                argv[argv.index('-MF')+1] = str(obj)+'.d'
                if not reserve:
                    for flag in ('-DENABLE_DECOMMIT=1', '-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1'):
                        self.assertEqual(argv.count(flag), 1)
                        argv[argv.index(flag)] = flag[:-1]+'0'
                run(prefix+'-'+str(index), argv, original['cwd'])
                objects.append(obj)
            binary = output/prefix
            run(prefix+'-link', [compiler, '--driver-mode=gcc', '-target', 'aarch64-linux-gnu', '-no-pie', '-pthread',
                                 output/'fixture.o', output/'bridge.o', output/'aligned.o', *objects, '-o', binary])
            outcomes.append(json.loads(run(prefix+'-run', [binary, prefix])))
            if reserve:
                outcomes.append(json.loads(run('reserve-retry-run', [binary, 'reserve-retry'])))
        self.assertEqual(outcomes[0]['rejected_span_bytes'], 256*1024*1024)
        self.assertLessEqual(outcomes[1]['peak_committed'], 16*1024*1024)
        self.assertTrue(outcomes[1]['preservation'] and outcomes[1]['accounting'])
        self.assertTrue(outcomes[2]['same_page_retry'] and outcomes[2]['fresh_span_retry'])
        (output/'result.json').write_text(json.dumps(dict(outcomes=outcomes, fixture_sha256=sha(fixture), public_facade_transform_sha256=sha(transform),
            production_sources_unchanged=True, both_objects_tls_only_el1_to_el0=True,
            scope='Real allocator and native objects with bounded host typed backing, not a guest memory measurement'), indent=2)+'\n')


if __name__ == '__main__':
    unittest.main()
