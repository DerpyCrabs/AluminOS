import copy
import unittest
from browser_animation import page_scanouts


class PageScanouts(unittest.TestCase):
    def fixture(self):
        events=[]
        def emit(kind,view,operation,detail=0):
            events.append(dict(sequence=len(events)+1,guest_ns=len(events)*100,kind=kind,view=view,operation=operation,detail=detail))
        # A third page image becomes ready but never enters this output.
        for image,view in [(10,4),(11,4),(12,4),(20,2)]:emit('gpu-paint-image',view,image,image)
        for frame,sources in enumerate(([10,10,20],[10,20],[11,20]),1):
            emit('gpu-encode-start',1,frame)
            for image in sources:emit('gpu-source-image',1,frame,image)
            emit('gpu-source-count',1,frame,len(sources))
            emit('gpu-submitted',1,frame)
            emit('gpu-presented',1,frame,frame*8_333_333)
        return events,dict(first_presentation_sequence=1,last_presentation_sequence=len(events))

    def test_ready_unshown_repeats_and_clipped_pieces_are_not_new_frames(self):
        events,interval=self.fixture()
        result=page_scanouts(events,interval,4,1)
        self.assertEqual(result['completed_frames'],3)
        self.assertEqual(result['distinct_page_images'],2)
        self.assertEqual(result['page_image_changes'],2)
        self.assertEqual(result['repeated_page_frames'],1)
        self.assertEqual(result['frames_without_page'],0)
        self.assertEqual(result['page_change_hardware_interval_ns']['max'],16_666_666)
        self.assertAlmostEqual(result['page_change_intervals_per_second'],60,places=4)
        with self.assertRaises(ValueError):page_scanouts(events,interval,4,0)

    def test_inflight_last_frame_is_not_counted(self):
        events,interval=self.fixture()
        result=page_scanouts(events[:-1],interval,4,1)
        self.assertEqual(result['completed_frames'],2)
        self.assertEqual(result['distinct_page_images'],1)
        self.assertEqual(result['repeated_page_frames'],1)

    def test_sources_before_observation_are_joined(self):
        events,interval=self.fixture()
        interval['first_presentation_sequence']=next(r['sequence'] for r in events if r['kind']=='gpu-presented')
        self.assertEqual(page_scanouts(events,interval,4,1)['distinct_page_images'],2)

    def test_missing_source_and_submission_evidence_is_rejected(self):
        events,interval=self.fixture()
        for kind in ('gpu-encode-start','gpu-source-image','gpu-source-count','gpu-submitted','gpu-paint-image'):
            with self.subTest(kind=kind):
                broken=copy.deepcopy(events)
                broken.pop(next(i for i,r in enumerate(broken) if r['kind']==kind))
                with self.assertRaises(ValueError):page_scanouts(broken,interval,4,1)

    def test_device_clock_regression_is_rejected(self):
        events,interval=self.fixture()
        rows=[r for r in events if r['kind']=='gpu-presented']
        rows[1]['detail']=rows[0]['detail']
        with self.assertRaises(ValueError):page_scanouts(events,interval,4,1)

    def test_missing_page_is_not_a_new_frame(self):
        events,interval=self.fixture()
        for r in events:
            if r['kind']=='gpu-source-image' and r['operation']==2:r['detail']=20
        result=page_scanouts(events,interval,4,1)
        self.assertEqual(result['frames_without_page'],1)
        self.assertEqual(result['page_image_changes'],2)


if __name__=='__main__':unittest.main()
