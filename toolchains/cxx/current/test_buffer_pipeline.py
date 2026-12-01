"""Exercise the prepared Rust compositor's native surface leases and damage tracking."""
from pathlib import Path
import subprocess
import sys
import unittest


SOURCE = (Path(sys.argv.pop(1)) if len(sys.argv) > 1
          else Path('target/ladybird-upgrade/prepared-current/ladybird')).resolve()


class BufferPipeline(unittest.TestCase):
    def test_retained_frames_leave_a_target_without_early_reuse(self):
        manifest = SOURCE / 'Services/Compositor/Rust/Cargo.toml'
        for case in (
            'native_surfaces_are_reusable_only_after_presentation_releases_them',
            'a_late_full_repaint_is_owed_to_the_other_stores',
        ):
            with self.subTest(case=case):
                result = subprocess.run(
                    ['cargo', 'test', '--locked', '--manifest-path', str(manifest), '--lib', case],
                    cwd=SOURCE, stdout=subprocess.PIPE, text=True, check=True,
                )
                self.assertIn('1 passed', result.stdout, result.stdout)


if __name__ == '__main__':
    unittest.main()
