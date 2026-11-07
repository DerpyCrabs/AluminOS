import unittest
from scanout_drag import ready, Drag,point_events,inspect

class DragTests(unittest.TestCase):
    def layout(self):return dict(focused=9,windows={9:(32,72,1856,1152)},output=(1920,1280))
    def test_startup_layout_waits_for_a_focused_window(self):
        self.assertFalse(ready(None))
        self.assertFalse(ready(dict(focused=0,windows={},output=(1920,1280))))
        self.assertFalse(ready(dict(focused=9,windows={8:(32,72,1856,1152)},output=(1920,1280))))
        self.assertTrue(ready(self.layout()))
    def test_uses_actual_geometry_and_releases_at_origin(self):
        d=Drag(self.layout(),100)
        self.assertEqual(d.point,(52,90));self.assertEqual(d.view,9);self.assertEqual(d.begin()[-1]['data']['down'],True)
        for offset in [0,500_000_000,1_500_000_000,2_000_000_000]:
            events=d.step(100+offset)
            self.assertTrue(all(0<=e['data']['value']<=32767 for e in events))
        self.assertEqual(d.step(d.end_ns)[:2],d.begin()[:2])
        self.assertTrue(d.finished);self.assertIsNone(d.step(d.end_ns+1))
    def test_motion_acceptance_requires_changed_presented_geometry_and_return(self):
        def events(xs):
            rows=[]
            for i,x in enumerate(xs):
                for kind,view,operation,detail in [('scanout-begun',0,i+1,(i+1)*1000),
                    ('layout-begin',2,i+1,1),('layout-output',2,(1920<<32)|1280,i+1),
                    ('layout-window',9,(x<<32)|72,(1856<<32)|1152),('layout-end',2,i+1,9)]:
                    rows.append(dict(sequence=len(rows)+1,guest_ns=(i+1)*100,kind=kind,view=view,operation=operation,detail=detail))
            return rows
        summary=Drag(self.layout(),0).summary()
        result=inspect(events([32,40,20,32]),summary)
        self.assertEqual(result['presented_geometry_changes'],2)
        # Startup geometry predates the completed layout used to begin the drag.
        startup=events([32,32,40,20,32])
        startup[3]['operation']=0
        startup[3]['detail']=(1024<<32)|768
        bounded=dict(summary,layout_sequence=10)
        self.assertEqual(inspect(startup,bounded)['presented_geometry_changes'],2)
        startup[13]['detail']=(1024<<32)|768
        with self.assertRaisesRegex(ValueError,'non-horizontal geometry'):
            inspect(startup,bounded)
        gpu_events=events([32,40,20,32])
        for row in gpu_events:
            if row['kind']=='scanout-begun':row['kind']='gpu-presented'
        self.assertEqual(inspect(gpu_events,summary),result)
        secondary=[]
        for row in gpu_events:
            if row['kind']=='gpu-presented':
                row=dict(row,view=1)
                secondary.extend([row,dict(row,kind='layout-presented')])
            else:secondary.append(row)
        for i,row in enumerate(secondary):row['sequence']=i+1
        self.assertEqual(inspect(secondary,summary)['presented_geometry_changes'],2)
        broken=[dict(r) for r in secondary];broken[1]['operation']=999
        with self.assertRaisesRegex(ValueError,'matching output'):inspect(broken,summary)

        mixed=[]
        for row in gpu_events:
            if row['kind']=='gpu-presented':mixed.append(dict(row,kind='scanout-begun'))
            if row['kind']=='gpu-presented':mixed.append(dict(row,view=1,detail=row['detail']//2))
            mixed.append(dict(row))
        for i,row in enumerate(mixed):row['sequence']=i+1
        self.assertEqual(inspect(mixed,summary)['active_presentations'],result['active_presentations'])
        self.assertTrue(result['active_sequences_complete'])
        self.assertEqual((result['first_presentation_sequence'],result['last_presentation_sequence']),(6,16))
        incomplete=events([32,40,20,32])
        for row in incomplete[10:]:row['sequence']+=1
        with self.assertRaisesRegex(ValueError,'incomplete trace'):
            inspect(incomplete,summary)
        for xs in ([32,32,32],[32,40,20]):
            with self.assertRaises(ValueError):inspect(events(xs),summary)

    def test_sustained_fast_input_has_distinct_positions_and_exact_release(self):
        d=Drag(self.layout(),0,duration_ns=30_000_000_000,rate=120,cycle_ns=1_000_000_000)
        positions=[]
        for n in range(3600):
            packet=d.step(round(n*1_000_000_000/120))
            self.assertIsNotNone(packet)
            positions.append(packet[0]['data']['value'])
        self.assertTrue(all(a!=b for a,b in zip(positions,positions[1:])))
        self.assertEqual(d.summary()['events'],3600)
        self.assertEqual(d.summary()['host_missed_periods'],0)
        release=d.step(d.end_ns)
        self.assertEqual(release[:2],d.begin()[:2])
        self.assertFalse(release[-1]['data']['down'])
        for kwargs in [dict(rate=0),dict(rate=1001),dict(cycle_ns=0),dict(duration_ns=0)]:
            with self.assertRaises(ValueError):Drag(self.layout(),0,**kwargs)

    def test_small_polling_delay_does_not_accumulate_cadence_drift(self):
        d=Drag(self.layout(),0);d.step(0);d.step(d.period_ns+2_000_000)
        self.assertEqual(d.next_ns,2*d.period_ns)

    def test_no_catchup_bursts_and_bad_layout_rejected(self):
        d=Drag(self.layout(),0);d.step(100_000_000)
        self.assertGreater(d.late,0);self.assertIsNone(d.step(100_000_001))
        for bad in [None,dict(focused=2,windows={},output=(1,1)),dict(focused=9,windows={9:(0,0,1920,1280)},output=(1920,1280))]:
            with self.assertRaises(ValueError):Drag(bad,0)
        with self.assertRaises(ValueError):point_events(1920,0,(1920,1280))

if __name__=='__main__':unittest.main()
