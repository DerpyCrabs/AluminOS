"""Keep native Library auto-launch confined to the local desktop profile.

The ARM owner_adapter Rust test executes the actual queued native root launch;
this guard checks that shell startup reaches it only after successful creation.
"""
from pathlib import Path
import re
import sys
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]


class Startup(unittest.TestCase):
    def test_local_profile_queues_native_library_after_shell_success(self):
        source = (ROOT / 'kernel/src/shell_native.rs').read_text()
        startup = source.split('pub fn start() {', 1)[1].split('\npub fn tick()', 1)[0]
        launch = re.search(
            r'#\[cfg\(feature="test-browser-local-desktop"\)\]\s*\{\n(.*?)^\s*\}',
            startup,
            re.MULTILINE | re.DOTALL,
        )
        self.assertIsNotNone(launch)
        block = launch.group(1)
        self.assertEqual(startup.count('crate::derp_native::request_root()'), 1)
        self.assertIn('crate::derp_native::request_root()', block)
        self.assertIn('result.expect(', block)
        self.assertLess(startup.index('assert_eq!(status,0,'), launch.start())
        self.assertLess(startup.index('crate::derp_native::initialize()'), launch.start())
        self.assertNotIn('close', block)


if __name__ == '__main__':
    unittest.main()
