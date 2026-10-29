import unittest
from visual_timing import VisualTimeline, navigation_events, STABLE_NS, native_profile_window, PROTOCOL

class Timing(unittest.TestCase):
    def test_profile_uses_selected_frame_clock_and_excludes_confirmation(self):
        sample = dict(clock='CLOCK_MONOTONIC', clock_origin_ns=9000000000,
                      navigation_action_elapsed_ns=100, capture_elapsed_ns=300,
                      host_seen_ns=99999999999)
        timing = dict(timing_protocol=PROTOCOL, navigation_action_ns=100, final_frame_capture_ns=300,
                      stability_ns=STABLE_NS)
        window = native_profile_window(sample, timing)
        self.assertEqual((window['profile_start_ns'], window['profile_end_ns']), (9000000100, 9000000300))
        for change in [dict(clock='CLOCK_REALTIME'), dict(clock_origin_ns=None),
                       dict(navigation_action_elapsed_ns=101), dict(capture_elapsed_ns=301)]:
            with self.assertRaises(ValueError): native_profile_window(dict(sample, **change), timing)

    def test_last_change_and_confirmation_excluded(self):
        t=VisualTimeline();t.observe(0,10,'blank',False)
        self.assertTrue(t.observe(30,40,'partial',True,20))
        self.assertTrue(t.observe(50,60,'final',True,20))
        t.observe(70,60+STABLE_NS-1,'final',True,20)
        self.assertIsNone(t.result())
        t.observe(61+STABLE_NS,62+STABLE_NS,'final',True,20)
        r=t.result()
        self.assertEqual(r['duration_ms'],40/1e6)
        self.assertEqual(r['duration_lower_ms'],10/1e6)
        self.assertEqual(r['observation_uncertainty_ms'],30/1e6)
        self.assertEqual(r['content_sha256'],'final')

    def test_unchanged_blank_and_later_blank_never_accept(self):
        t=VisualTimeline();t.observe(0,10,'blank',False)
        t.observe(30,40,'blank',False,20)
        t.observe(50,STABLE_NS+50,'blank',False,20)
        self.assertIsNone(t.result())
        t.observe(STABLE_NS+60,STABLE_NS+70,'content',True,20)
        t.observe(STABLE_NS+80,STABLE_NS+90,'blank',False,20)
        t.observe(STABLE_NS+100,3*STABLE_NS,'blank',False,20)
        self.assertIsNone(t.result())

    def test_timestamp_rejection(self):
        for begin,end,nav in [(9,8,None),(9,11,12)]:
            with self.assertRaises(ValueError): VisualTimeline().observe(begin,end,'x',True,nav)
        t=VisualTimeline();t.observe(10,20,'x',True,0)
        with self.assertRaises(ValueError): t.observe(19,21,'x',True,0)
        with self.assertRaises(ValueError): t.observe(21,22,'x',True,1)

    def test_enter_is_last_and_url_typing_separate(self):
        events=navigation_events('https://aluminos.test/speedometer/')
        enter=lambda e:e['data']['key']['data']=='ret'
        self.assertFalse(any(enter(e) for command in events[:-1] for e in command))
        self.assertEqual([e['data']['down'] for e in events[-1]],[True,False])
        self.assertTrue(all(enter(e) for e in events[-1]))
        with self.assertRaises(ValueError):navigation_events('https://example.test/a b')

if __name__=='__main__': unittest.main()
