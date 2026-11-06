import unittest
from video_scanouts import summarize

class VideoScanouts(unittest.TestCase):
    def rows(self):
        rows=[]
        def add(kind,view,operation,detail):rows.append(dict(sequence=len(rows)+1,guest_ns=1000000000+paint*16666667,kind=kind,view=view,operation=operation,detail=detail))
        # Two distinct decoded frames across three page images and scanouts.
        for paint,video,pts in [(1,10,0),(2,10,0),(3,11,16666667)]:
            add('gpu-paint-video',4,paint,video);add('video-frame-timing',video,pts,16666667)
            add('video-clock-observed',video,paint,1000000000+paint*16666667-1000000)
            add('video-clock-media',video,paint,pts);add('video-clock-state',video,paint,3)
            add('gpu-paint-image',4,paint,100+paint)
            add('gpu-encode-start',0,paint,0);add('gpu-source-image',0,paint,100+paint)
            add('gpu-source-count',0,paint,1);add('gpu-submitted',0,paint,0);add('gpu-presented',0,paint,paint*16666667)
        return rows
    def test_repeat_page_images_do_not_count_as_new_decoded_frames(self):
        out=summarize(self.rows(),4,0,1,999)
        self.assertEqual(out['distinct_decoded_frames'],2)
        self.assertEqual(out['completed_scanouts'],3)
        self.assertEqual(out['presentation_drift_ns'],16666667)
        self.assertEqual(out['audio_clock_frames'],3)
        self.assertTrue(all(r['observed_av_lag_ns']==1000000 for r in out['frames']))
    def test_rejects_missing_timing_sources_and_completion(self):
        for kind in ['video-frame-timing','gpu-paint-image','gpu-submitted','gpu-source-count','gpu-presented','video-clock-media','video-clock-state','video-clock-observed']:
            with self.subTest(kind=kind),self.assertRaises(ValueError):summarize([r for r in self.rows() if r['kind']!=kind],4,0,1,999)
    def test_monotonic_clock_is_not_reported_as_audio_synchronization(self):
        rows=self.rows()
        for r in rows:
            if r['kind']=='video-clock-state':r['detail']=2
        out=summarize(rows,4,0,1,999)
        self.assertEqual(out['audio_clock_frames'],0)
        self.assertTrue(all(r['observed_av_lag_ns'] is None for r in out['frames']))
    def test_rejects_seek_epoch_and_incompatible_observation_clock(self):
        for field,value in [('video-clock-state',7),('video-clock-observed',2**62)]:
            rows=self.rows();[r for r in rows if r['kind']==field][-1]['detail']=value
            with self.assertRaises(ValueError):summarize(rows,4,0,1,999)
    def test_rejects_reused_identity_with_different_timestamp(self):
        rows=self.rows();[r for r in rows if r['kind']=='video-frame-timing'][1]['operation']=1
        with self.assertRaises(ValueError):summarize(rows,4,0,1,999)

if __name__=='__main__':unittest.main()
