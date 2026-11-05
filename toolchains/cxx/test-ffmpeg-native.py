#!/usr/bin/env python3
"""Regression coverage for requested hardware acceleration failing closed."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

RECIPE = Path(__file__).with_name('ffmpeg-native.sh')


class VulkanConfiguration(unittest.TestCase):
    def run_recipe(self, enabled=True, requested=True, invalid=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for path in ('source/ffmpeg', 'bin', 'headers/vulkan', 'prefix/lib'):
                (root / path).mkdir(parents=True)
            (root / 'headers/vulkan/vulkan.h').touch()
            recipe = root / 'ffmpeg-native.sh'
            recipe.write_text(RECIPE.read_text())
            (root / 'ffmpeg-native-vulkan.patch').write_text(
                '--- a/loader.c\n+++ b/loader.c\n@@ -1 +1 @@\n-dynamic loader\n+owned device\n')
            loader = root / 'source/ffmpeg/loader.c'
            loader.write_text('dynamic loader\n')
            configure = root / 'source/ffmpeg/configure'
            configure.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > arguments\n'
                                 + f"echo '#define CONFIG_H264_VULKAN_HWACCEL {int(enabled)}' > config_components.h\n")
            configure.chmod(0o755)
            for name, body in (('llvm-nm', 'echo "malloc T 0 0"'),
                               ('make', 'echo "$@" >> "$CALLS"')):
                executable = root / 'bin' / name
                executable.write_text('#!/bin/sh\n' + body + '\n')
                executable.chmod(0o755)
            env = dict(os.environ, PATH=str(root / 'bin') + ':' + os.environ['PATH'],
                       ALUMINOS_LLVM=str(root / 'bin'), ALUMINOS_SYSROOT=str(root / 'sysroot'),
                       CALLS=str(root / 'calls'))
            env.pop('ALUMINOS_FFMPEG_VULKAN_HEADERS', None)
            if requested:
                env['ALUMINOS_FFMPEG_VULKAN_HEADERS'] = 'relative' if invalid else str(root / 'headers')
            command = ['bash', '-euo', 'pipefail', '-c',
                'work=$1; src=$1/source; prefix=$1/prefix; arch=x86_64; jobs=1; '
                'target_flags=; target_cxx_flags=; source "$2"', 'test', str(root), str(recipe)]
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            if requested and not invalid:
                self.assertEqual(loader.read_text(), 'owned device\n', result.stderr)
                # A second build must recognize the patch rather than reverse it.
                repeated = subprocess.run(command, env=env, capture_output=True, text=True)
                self.assertEqual(repeated.returncode, result.returncode, repeated.stderr)
                self.assertEqual(loader.read_text(), 'owned device\n')
            arguments = root / 'build/x86_64-ffmpeg/arguments'
            return result.returncode, arguments.read_text() if arguments.exists() else '', (root / 'calls').exists()

    def test_requested_accelerator_is_required_before_build_or_install(self):
        code, arguments, built = self.run_recipe(enabled=False)
        self.assertNotEqual(code, 0)
        self.assertIn('--enable-hwaccel=h264_vulkan', arguments)
        self.assertFalse(built)

    def test_verified_configuration_builds(self):
        code, arguments, built = self.run_recipe()
        self.assertEqual(code, 0)
        self.assertIn('--enable-vulkan', arguments)
        self.assertTrue(built)

    def test_cpu_configuration_does_not_require_vulkan(self):
        code, arguments, built = self.run_recipe(enabled=False, requested=False)
        self.assertEqual(code, 0)
        self.assertNotIn('--enable-vulkan', arguments)
        self.assertTrue(built)

    def test_invalid_headers_stop_before_configuration(self):
        code, arguments, built = self.run_recipe(invalid=True)
        self.assertNotEqual(code, 0)
        self.assertEqual(arguments, '')
        self.assertFalse(built)


if __name__ == '__main__':
    unittest.main()
