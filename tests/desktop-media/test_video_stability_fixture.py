import unittest
from prepare_video_stability import verify_timeline

class Timeline(unittest.TestCase):
    def frames(self):
        return [dict(best_effort_timestamp_time=f'{i/60:.6f}',width=1280,height=720) for i in range(10800)]
    def test_full_continuous_timeline(self):
        self.assertEqual(verify_timeline(self.frames())['frames'],10800)
    def test_rejects_resets_gaps_duplicates_wrong_extent_and_short_clip(self):
        for variant in ('reset','gap','duplicate','extent','short'):
            frames=self.frames()
            if variant=='reset':frames[240]['best_effort_timestamp_time']='0'
            if variant=='gap':frames[600]['best_effort_timestamp_time']='10.1'
            if variant=='duplicate':frames[600]=frames[599].copy()
            if variant=='extent':frames[600]['width']=640
            if variant=='short':frames.pop()
            with self.subTest(variant=variant),self.assertRaises(ValueError):verify_timeline(frames)

if __name__=='__main__':unittest.main()
