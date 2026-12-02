#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import tempfile
import unittest
import subprocess
import sys
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('rebuild_engine', Path(__file__).with_name('rebuild-engine.py'))
module = importlib.util.module_from_spec(spec)
with patch.object(sys, 'path', [str(Path(__file__).resolve().parent), *sys.path]):
    spec.loader.exec_module(module)
    engine_spec = importlib.util.spec_from_file_location('build_engine', Path(__file__).with_name('build-engine.py'))
    engine = importlib.util.module_from_spec(engine_spec)
    engine_spec.loader.exec_module(engine)


class Rebuild(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_command_uses_runner_cpu_count(self):
        for cores in (16, 20):
            with self.subTest(cores=cores), patch.object(module.os, 'cpu_count', return_value=cores):
                argv = module.command(self.root)
                self.assertEqual(argv[argv.index('--jobs') + 1], str(cores))

    def test_engine_jobs_range(self):
        paths = ['--sources', '.', '--work', '.', '--sdk', '.', '--rust-work', '.']
        self.assertEqual(engine.parse_args(paths + ['--jobs', '20']).jobs, 20)
        for value in ('0', '257'):
            with self.subTest(value=value), self.assertRaises(SystemExit) as error:
                engine.parse_args(paths + ['--jobs', value])
            self.assertEqual(error.exception.code, 2)

    def test_game_edit_reuses_browser_but_recipe_sdk_and_output_edits_rebuild(self):
        sdk=self.root/'target/current-sdk'
        for name in ('bootstrap-runtime.complete','sysroots','host','host-browser',
                     'link-driver',f'build/{module.architecture()}-libc/libc.a'):
            path=sdk/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(name)
        recipe=self.root/'toolchains/cxx/recipe.py'
        recipe.parent.mkdir(parents=True);recipe.write_text('browser recipe')
        game=self.root/'toolchains/vkquake/entry.c'
        game.parent.mkdir(parents=True);game.write_text('game one')
        manifest=self.root/'target/browser-package/manifest.json'
        calls=[]
        def produce():
            calls.append(1);manifest.parent.mkdir(parents=True,exist_ok=True)
            manifest.write_text('browser package')
            return str(manifest)+'@'+'a'*64
        scripts=Path(__file__).resolve().parents[3]/'scripts'
        with patch.object(sys,'path',[str(scripts),*sys.path]):
            def build():
                return module.desktop_browser_package(self.root, produce, module.command(self.root, desktop=True))
            with patch.object(module.os, 'cpu_count', return_value=16):
                first = build()
            with patch.object(module.os, 'cpu_count', return_value=20):
                self.assertEqual(build(), first)
            self.assertEqual(len(calls), 1)
            first=build();game.write_text('game two');self.assertEqual(build(),first)
            self.assertEqual(len(calls),1)
            consumer=self.root/'toolchains/cxx/current/freeze.py'
            consumer.parent.mkdir(parents=True);consumer.write_text('closure admission')
            consumer_test=consumer.with_name('test_freeze.py');consumer_test.write_text('admission test')
            self.assertEqual(build(),first)
            consumer.write_text('updated admission');consumer_test.write_text('updated admission test')
            self.assertEqual(build(),first);self.assertEqual(len(calls),1)
            recipe.write_text('browser changed');build();self.assertEqual(len(calls),2)
            (sdk/'host-browser').write_text('SDK changed');build();self.assertEqual(len(calls),3)
            manifest.write_text('tampered package');build();self.assertEqual(len(calls),4)
            for count, path in enumerate(('personality/libc/browser/include/aluminos/browser-stream-v2.h',
                                          'personality/browser-shell/NativeBridge.cpp'), start=5):
                header = self.root/path
                header.parent.mkdir(parents=True, exist_ok=True)
                header.write_text('updated browser input')
                build()
                self.assertEqual(len(calls), count)

    def test_publication_output_requires_one_valid_manifest(self):
        invocation=self.root/'invocation';invocation.mkdir()
        record=b'{"manifest":"/system/manifest.json","sha256":"'+b'a'*64+b'"}\n'
        result=subprocess.CompletedProcess([],0,stdout=record,stderr=b'')
        with patch.object(module.subprocess,'run',return_value=result):
            package=module.complete_desktop(self.root,invocation,'/browser/manifest.json@'+'b'*64)
        self.assertEqual(package['manifest'],'/system/manifest.json')
        for output in (b'',record+record,b'{"manifest":"relative","sha256":"bad"}\n'):
            with patch.object(module.subprocess,'run',return_value=subprocess.CompletedProcess([],0,stdout=output,stderr=b'')):
                with self.assertRaises(ValueError):module.complete_desktop(self.root,invocation,'input')


if __name__ == '__main__': unittest.main()
