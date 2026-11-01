import unittest
from menus import assess_dismissal
from window_progress import name_hash
class DismissalTests(unittest.TestCase):
    def events(self):
        return [dict(sequence=i,guest_ns=ms*1_000_000,kind=kind,view=view,operation=op,detail=detail)
            for i,(ms,kind,view,op,detail) in enumerate([
                (10,'user-mark',5,name_hash('aluminos.menu.work.start'),0),
                (20,'input',0,0,0),(22,'layout-begin',2,8,1),
                (22,'layout-window',5,0,(100<<32)|100),(22,'layout-end',2,8,5),
                (610,'user-mark',5,name_hash('aluminos.menu.work.end'),0)],1)]
    def test_requires_native_scanout_inside_work_and_latency_budget(self):
        self.assertEqual(assess_dismissal(self.events(),5,0)['dismiss_ms'],2)
        for mutate in ('late','slow','gap','open','wrong-view'):
            events=self.events()
            if mutate in ('late','slow'):
                for e in events[2:5]:e['guest_ns']=(620 if mutate=='late' else 150)*1_000_000
            if mutate=='gap':events.pop(1)
            if mutate=='open':events[2]['detail']|=1<<48
            with self.subTest(mutate=mutate),self.assertRaises(ValueError):assess_dismissal(events,6 if mutate=='wrong-view' else 5,0)
