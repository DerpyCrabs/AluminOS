#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import tempfile
import unittest
import subprocess
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('rebuild_engine', Path(__file__).with_name('rebuild-engine.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class Rebuild(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        work = self.root/'target/ladybird-upgrade'
        self.cache = work/'build-web/CMakeCache.txt'
        self.cache.parent.mkdir(parents=True)
        self.values = {
            'LADYBIRD_SOURCE_DIR': work/'prepared-current/ladybird',
            'ALUMINOS_CURRENT_DEPS': work/'prepared-current',
            'ALUMINOS_CURRENT_SDK': work/'current-sdk',
            'ALUMINOS_RUST_WORK': work/'rust-recipe',
            'CMAKE_TOOLCHAIN_FILE': self.root/'toolchains/cxx/cmake/aluminos.cmake',
            'CMAKE_BUILD_TYPE': 'Release',
            'ALUMINOS_CURRENT_SKIA_BUILD': work/'build-skia',
            **{'ALUMINOS_CURRENT_'+key: 'ON' for key in ('GRAPHICS','WEB','PAGE','GPU_PAGE','BROWSER','DESKTOP')},
        }

    def write(self):
        self.cache.write_text(''.join(f'{key}:STRING={value}\n' for key,value in self.values.items()))

    def test_desktop_publishes_both_applications_using_the_same_runtime(self):
        invocation=self.root/'invocation';invocation.mkdir()
        record=b'{"manifest":"/system/manifest.json","sha256":"'+b'a'*64+b'"}\n'
        result=subprocess.CompletedProcess([],0,stdout=record,stderr=b'')
        with patch.object(module.subprocess,'run',return_value=result) as run:
            package=module.complete_desktop(self.root,invocation,'/browser/manifest.json@'+'b'*64)
        self.assertEqual(package['manifest'],'/system/manifest.json')
        self.assertEqual(run.call_args.kwargs['env']['ALUMINOS_CURRENT_ENGINE'],'/browser/manifest.json@'+'b'*64)
        self.assertEqual(run.call_args.args[0][-1],str(self.root/'toolchains/vkquake/build.py'))
        for output in (b'',record+record,b'{"manifest":"relative","sha256":"bad"}\n'):
            with patch.object(module.subprocess,'run',return_value=subprocess.CompletedProcess([],0,stdout=output,stderr=b'')):
                with self.assertRaises(ValueError):module.complete_desktop(self.root,invocation,'input')

    def test_preserves_gpu_and_cpu_modes_in_same_build_directory(self):
        self.write()
        gpu = module.command(self.root)
        storage = module.command(self.root, storage=True)
        loop = module.command(self.root, loop=True)
        self.assertEqual(loop[loop.index('--target')+1], 'AluminOSCurrentLoopProbe')
        self.assertIn('--gpu-page', loop)
        self.assertEqual(storage[storage.index('--target')+1], 'AluminOSCurrentStorageProbe')
        cpu_browser = module.command(self.root, cpu_browser=True)
        self.assertNotIn('--desktop', cpu_browser)
        self.assertIn('--gpu-page', cpu_browser)
        self.assertIn('--desktop', gpu)
        self.assertIn('--gpu-page', gpu)
        self.assertIn('--skia-build', gpu)
        self.values['ALUMINOS_CURRENT_DESKTOP'] = self.values['ALUMINOS_CURRENT_GPU_PAGE'] = 'OFF'
        self.write()
        cpu = module.command(self.root)
        for option in ('--desktop','--gpu-page','--skia-build'): self.assertNotIn(option, cpu)
        self.assertEqual(gpu[gpu.index('--work')+1], cpu[cpu.index('--work')+1])

    def test_desktop_build_restores_shell_after_cpu_fixture_without_new_tree(self):
        self.values['ALUMINOS_CURRENT_DESKTOP'] = 'OFF'
        self.write()
        desktop = module.command(self.root, desktop=True)
        self.assertIn('--desktop', desktop)
        self.assertIn('--gpu-page', desktop)
        self.assertEqual(desktop[desktop.index('--work')+1], str(self.cache.parent))
        self.values['ALUMINOS_CURRENT_GPU_PAGE'] = 'OFF'
        self.write()
        with self.assertRaises(ValueError): module.command(self.root, desktop=True)

    def test_unknown_inputs_and_incomplete_configurations_fail_before_build(self):
        original = dict(self.values)
        for key,value in [('LADYBIRD_SOURCE_DIR','/other/ladybird'),('ALUMINOS_CURRENT_WEB','OFF'),
                          ('ALUMINOS_CURRENT_GPU_PAGE','OFF'),('CMAKE_BUILD_TYPE','Debug'),
                          ('ALUMINOS_CURRENT_SKIA_BUILD','/other/skia'),('ALUMINOS_CURRENT_DESKTOP','')]:
            self.values = {**original,key:value}; self.write()
            with self.assertRaises(ValueError): module.command(self.root)
        self.values = original; self.write()
        with self.cache.open('a') as output: output.write('ALUMINOS_CURRENT_WEB:BOOL=ON\n')
        with self.assertRaises(ValueError): module.command(self.root)


if __name__ == '__main__': unittest.main()
