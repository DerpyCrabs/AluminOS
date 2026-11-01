import unittest
from window_progress import assess_compositor, name_hash

class CompositorProgress(unittest.TestCase):
    def events(self, published=200_000_000):
        rows=[('user-mark',100_000_000,7,name_hash('aluminos.work.js.start'),0),
            ('input',190_000_000,0,0,0),('layout-begin',published,2,9,1),
            ('layout-window',published,7,(180<<32)|140,(400<<32)|300),
            ('layout-end',published,2,9,7),
            ('user-mark',700_000_000,7,name_hash('aluminos.work.js.end'),0)]
        rows.sort(key=lambda r:r[1])
        return [dict(sequence=i+1,kind=k,guest_ns=t,view=v,operation=o,detail=d) for i,(k,t,v,o,d) in enumerate(rows)]
    def test_scanout_inside_busy_interval_passes(self):
        result=assess_compositor(self.events(),7,'js',(180,140,400,300))
        self.assertTrue(result['passed']);self.assertEqual(result['input_to_scanout_ms'],10)
    def test_eventual_or_slow_presentation_is_not_independence(self):
        for time in (400_000_000,710_000_000):
            self.assertFalse(assess_compositor(self.events(time),7,'js',(180,140,400,300))['passed'])
    def test_wrong_window_or_geometry_cannot_satisfy_movement(self):
        self.assertFalse(assess_compositor(self.events(),7,'js',(181,140,400,300))['passed'])
        rows=self.events();rows[3]['view']=8;rows[4]['detail']=8
        self.assertFalse(assess_compositor(rows,7,'js',(180,140,400,300))['passed'])
    def test_partial_trace_is_not_a_pass(self):
        with self.assertRaises(ValueError):assess_compositor(self.events()[1:],7,'js',(180,140,400,300))
        with self.assertRaises(ValueError):assess_compositor(self.events(),7,'js',(180,140,400,300),dropped=1)
