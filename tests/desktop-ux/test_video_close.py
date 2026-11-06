import unittest
from video_close import retirement
class Retirement(unittest.TestCase):
    def test_requires_active_decode_audio_and_acknowledged_close(self):
        source='AluminOS: VIDEO native-decoder closed frames=24 backend=nvk upload=0\nAluminOS: AUDIO HDA closed submitted=16384 nonzero=25000 played=8192 rate=48000 stopped=true healthy=true\nAluminOS: browser-native shell-closed view=4 proof=1\n'
        self.assertEqual(retirement(source,4)['decoder_frames'],24)
        for bad in [source.replace('frames=24','frames=240'),source.replace('frames=24','frames=0'),source.replace('upload=0','upload=1'),source.replace('nonzero=25000','nonzero=0'),source.replace('healthy=true','healthy=false'),source.replace('proof=1','proof=0'),source+source]:
            with self.assertRaises(ValueError):retirement(bad,4)
if __name__=='__main__':unittest.main()
