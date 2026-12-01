import importlib.util
import os
from pathlib import Path
import tempfile
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT/path)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


class TargetAbi(unittest.TestCase):
    def test_shader_builder_reuses_suitable_native_tool(self):
        shader = module('native_shader_tools', 'toolchains/vkquake/host_tools.py')
        env = {'PATH': '/usr/bin'}
        with patch.object(shader.shutil, 'which', return_value='/usr/bin/spirv-opt'), patch.object(shader.subprocess, 'check_output', return_value='--canonicalize-ids'), patch.object(shader.subprocess, 'run') as build:
            self.assertIs(shader.environment('/nonexistent', env), env)
            build.assert_not_called()

    def test_native_compiler_cache_survives_application_and_outer_stage_changes(self):
        current = ROOT/'toolchains/cxx/current'
        with patch.object(sys, 'path', [str(current), *sys.path]):
            bootstrap = module('native_bootstrap', 'toolchains/cxx/current/bootstrap_sdk.py')
        for host, target, backend in [('x86_64', 'x86-64', 'X86'), ('aarch64', 'aarch64', 'AArch64')]:
            with tempfile.TemporaryDirectory() as temporary:
                sdk = Path(temporary)
                compiler = sdk/'host/usr/lib/llvm-19/bin'
                compiler.mkdir(parents=True)
                library = compiler.parent/"lib"
                library.mkdir()
                (library/"libclang.so.19").write_bytes(b"existing bindgen library")
                for name in ('clang', 'clang++', 'llvm-ar', 'llvm-nm', 'llvm-readelf', 'ld.lld'):
                    (compiler/name).write_text('existing native compiler')
                (sdk/'bootstrap-runtime.complete').write_text(f'LLVM 19.1.1 and {host} runtime recipes completed\n')
                with patch.object(bootstrap.platform, 'machine', return_value=host), patch.object(bootstrap.subprocess, 'check_output', side_effect=['clang version 19.1.1', f'  {target} - native target']), patch.object(bootstrap, 'build_host_compiler') as build:
                    bootstrap.ensure_host_compiler(ROOT/'toolchains/cxx', sdk, 2)
                    (sdk/'unrelated-app.cpp').write_text('edited application')
                    bootstrap.ensure_host_compiler(ROOT/'toolchains/cxx', sdk, 2)
                    build.assert_not_called()
                    receipt = __import__('json').loads((sdk/'build/host-compiler.json').read_text())
                    self.assertEqual(receipt['identity']['dependency']['targets'], [backend])
                    (compiler/'clang').write_text('changed compiler installation')
                    bootstrap.ensure_host_compiler(ROOT/'toolchains/cxx', sdk, 2)
                    build.assert_called_once()

    def test_target_overrides_host_and_graphics_without_changing_tls_abi(self):
        target = module('target_abi', 'toolchains/cxx/current/target.py')
        for host in ('aarch64', 'x86_64'):
            for arch in ('aarch64', 'x86_64'):
                for graphics in ('virtio', 'nvidia'):
                    with self.subTest(host=host, arch=arch, graphics=graphics), patch.object(target.platform, 'machine', return_value=host), patch.dict(os.environ, ALUMINOS_ARCH=arch, ALUMINOS_GRAPHICS=graphics):
                        self.assertEqual(target.architecture(), arch)
                        flags = target.abi_flags()
                        if arch == 'aarch64':
                            self.assertIn('-mtp=el1', flags)
                            self.assertIn('-Ctarget-feature=+tpidr-el1', target.rust_flags())
                            self.assertNotIn('-mcmodel=kernel', flags)
                        else:
                            self.assertIn('-mno-red-zone', flags)
                            self.assertNotIn('-mtp=el1', flags)

    def test_shell_tools_select_host_architecture_not_guest(self):
        node = module('shell_node', 'ui/shell-web/node.py')
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for host, archive in [('aarch64', 'arm64'), ('x86_64', 'x64')]:
                binary = root/f'target/host-tools/node-v{node.VERSION}-linux-{archive}/bin/npm'
                binary.parent.mkdir(parents=True)
                binary.touch()
                with patch.object(node.shutil, 'which', return_value=None), patch.object(node.platform, 'machine', return_value=host), patch.dict(os.environ, ALUMINOS_ARCH='aarch64', PATH='/usr/bin'), patch.object(node.subprocess, 'run') as download:
                    env = node.environment(root)
                    self.assertEqual(env['PATH'], str(binary.parent)+':/usr/bin')
                    download.assert_not_called()

    def test_shell_keeps_a_suitable_installed_node(self):
        node = module('shell_node_existing', 'ui/shell-web/node.py')
        with patch.object(node.shutil, 'which', side_effect=lambda name: '/usr/bin/'+name), patch.object(node.subprocess, 'check_output', return_value='v26.12.1\n'), patch.object(node.subprocess, 'run') as download:
            self.assertEqual(node.environment('/nonexistent'), dict(os.environ))
            download.assert_not_called()
