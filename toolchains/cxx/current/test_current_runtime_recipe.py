"""Current SDK recipes must be authoritative, with no historical overrides."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from frg_reactivation import recipe, flags
from target import architecture
from bootstrap_sdk import select_sdk


class CurrentRecipeTests(unittest.TestCase):
    def test_reuses_populated_legacy_sdk(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            legacy = target / 'ladybird-upgrade/current-sdk'
            legacy.mkdir(parents=True)
            (legacy / 'receipt').write_text('preserved')
            default = target / 'current-sdk'
            default.mkdir()
            self.assertEqual(select_sdk(target), legacy)
            self.assertEqual(select_sdk(target), legacy)
            self.assertEqual((default / 'receipt').read_text(), 'preserved')

    def test_preserves_two_distinct_caches(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            for name in ('current-sdk', 'ladybird-upgrade/current-sdk'):
                cache = target / name
                cache.mkdir(parents=True)
                (cache / 'receipt').write_text(name)
            with self.assertRaisesRegex(ValueError, 'Conflicting SDK'):
                select_sdk(target)

    def test_current_arguments_and_duplicate_rejection(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            build = root/f'build/{architecture()}-libc'
            build.mkdir(parents=True)
            database = build/'compile_commands.json'
            argv = ['clang++', f'--target={architecture()}-unknown-aluminos', '-c', 'fresh.cpp', '-o', 'fresh.o']
            row = dict(directory=str(build), output='libc.a.p/fresh.o', arguments=argv)
            database.write_text(json.dumps([row]))
            self.assertEqual(recipe(root, 'fresh.o'), argv)
            self.assertEqual(flags(argv), [f'--target={architecture()}-unknown-aluminos'])
            database.write_text(json.dumps([row, row]))
            with self.assertRaises(ValueError):
                recipe(root, 'fresh.o')

    def test_shell_command_recipe(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            build = root/f'build/{architecture()}-libc'
            build.mkdir(parents=True)
            (build/'compile_commands.json').write_text(json.dumps([dict(
                directory=str(build), output='libc.a.p/a.o',
                command="clang++ -I'path with spaces' -c a.cpp -o a.o")]))
            self.assertEqual(recipe(root, 'a.o')[1], '-Ipath with spaces')


if __name__ == '__main__':
    unittest.main()
