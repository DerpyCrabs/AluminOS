import subprocess
import tempfile
from pathlib import Path
import unittest

from target_nvk_rust import adapt_video


class VideoPort(unittest.TestCase):
    def test_documented_video_module_compiles_without_std(self):
        source = '// SPDX-License-Identifier: MIT\n//! Video module.\n' + '''
pub fn owned_words() -> Box<[u32]> {
    Vec::from([std::mem::size_of::<u32>() as u32]).into_boxed_slice()
}
'''
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'video.rs').write_text(adapt_video(source))
            (root / 'lib.rs').write_text('#![no_std]\nextern crate alloc;\npub mod video;\n')
            subprocess.run(['rustc', '--edition=2021', '--crate-type=lib', str(root / 'lib.rs'),
                            '-o', str(root / 'video.rlib')], check=True)
        with self.assertRaises(ValueError):
            adapt_video('// SPDX-License-Identifier: MIT\nuse std::fs;\n')
        with self.assertRaises(ValueError):
            adapt_video('// SPDX-License-Identifier: GPL-2.0\n')
