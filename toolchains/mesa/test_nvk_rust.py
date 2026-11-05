import subprocess
import tempfile
from pathlib import Path
import unittest

from target_nvk_rust import adapt_video, adapt_h264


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

    def test_intra_only_sps_has_bounded_error_index(self):
        source = """
struct Sps { max_num_ref_frames: u8 }
struct Decoder { frame_num: u32 }
impl Decoder {
    fn index(&self, sps: &Sps) -> u32 {
        self.frame_num % u32::from(sps.max_num_ref_frames)
    }
}
#[test] fn reference_counts() {
    for references in 0..=16 {
        for frame_num in [0, 1, 16, 17, u32::MAX] {
            let got = Decoder {frame_num}.index(&Sps {max_num_ref_frames: references});
            let expected = if references == 0 {0} else {frame_num % u32::from(references)};
            assert_eq!(got, expected);
        }
    }
}
"""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'test.rs').write_text(adapt_h264(source))
            subprocess.run(['rustc', '--edition=2021', '--test', str(root / 'test.rs'),
                            '-o', str(root / 'test')], check=True)
            subprocess.run([str(root / 'test')], check=True)
        with self.assertRaises(ValueError):
            adapt_h264('changed upstream')
