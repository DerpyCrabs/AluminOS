import unittest
from window_lifecycle import resize_target,key_packet,transfer_target
from scanout_drag import point_events
class WindowLifecycleTests(unittest.TestCase):
    def test_resize_is_relative_and_preserves_position(self):
        for bounds in [(32,72,1856,1152),(48,72,800,560),(0,40,320,240)]:
            result=resize_target(bounds)
            self.assertEqual(result[:2],bounds[:2]);self.assertEqual(result[2:],(bounds[2]-96,bounds[3]-64))
            point_events(result[0]+result[2]-6,result[1]+result[3]-6,(3840,2160))
        for bad in [(0,0,319,240),(0,0,320,239)]:
            with self.assertRaises(ValueError):resize_target(bad)
    def test_transfer_uses_monitor_geometry_and_keeps_window_size(self):
        self.assertEqual(transfer_target((32,72,1856,1152),[(0,0,1920,1280),(1920,0,2560,1600)]),(1952,72,1856,1152))
        self.assertEqual(transfer_target((32,72,800,600),[(0,0,1920,1280),(1920,200,2560,1400)]),(1952,272,800,600))
        with self.assertRaises(ValueError):transfer_target((32,72,1856,1152),[(0,0,1920,1280),(1920,0,800,600)])
    def test_keyboard_modifiers_release_in_reverse_order(self):
        packet=key_packet('ctrl','a')
        self.assertEqual([(p['data']['key']['data'],p['data']['down']) for p in packet],[('ctrl',True),('a',True),('a',False),('ctrl',False)])

class LifecycleEvidenceTests(unittest.TestCase):
    def exercise(self,close_proof=True,restore=True,multiple=False):
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from types import SimpleNamespace
        from window_lifecycle import run
        base=(32,72,1856,1152);small=(32,72,1760,1088)
        other=(48,72,800,560);other_small=(48,72,704,496)
        def layout(sequence,windows,controls,focused=1):
            return dict(sequence=sequence,windows=windows,controls=controls,focused=focused,output=(1920,1280))
        controls={3:(14,4,132,31)}
        rows=[layout(10,{1:base},controls),layout(20,{1:small},controls),
              layout(30,{1:base if restore else small},controls),
              layout(40,{1:base},{**controls,1:(40,378,247,39)}),
              layout(50,{1:base,4:other},controls,4),layout(60,{1:base,4:other_small},controls,4),
              layout(65,{1:base,4:other_small},{**controls,102:(713,73,38,34)},4),layout(70,{1:base},controls)]
        if multiple:
            rows[3:3]=[layout(35,{1:(1952,72,1856,1152)},controls),layout(37,{1:base},controls)]
            for row in rows:row['output']=(4480,1600)
        if not restore:rows=rows[:3]
        class Trace:
            def __init__(self):self.index=-1;self.layouts=SimpleNamespace(current=None)
            def collect(self,force=False):
                self.index=min(self.index+1,len(rows)-1);self.layouts.current=rows[self.index]
        trace=Trace();calls=[]
        class Qmp:
            def call(self,name,args):calls.append((name,args))
        def serial():
            text='AluminOS: browser-native shell-created id=2 view=4\n' if trace.index>=4+2*int(multiple) else ''
            if trace.index>=7+2*int(multiple) and close_proof:text+='AluminOS: browser-native shell-closed view=4 proof=1\n'
            if multiple:text='AluminOS: browser-native gpu-output index=0 x=0 y=0 width=1920 height=1280\nAluminOS: browser-native gpu-output index=1 x=1920 y=0 width=2560 height=1600\n'+text
            return text
        parent=Path(__file__).resolve().parents[2]/'target/window-lifecycle-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent))
        counter=iter(range(10000))
        with patch('window_lifecycle.time.sleep'),patch('window_lifecycle.time.monotonic',side_effect=lambda:next(counter)):
            result=run(Qmp(),trace,serial,out)
        return result,calls
    def test_all_presented_transitions_and_retirement_are_required(self):
        result,calls=self.exercise()
        self.assertTrue(result['verified']);self.assertEqual(result['secondary'],4)
        self.assertTrue(calls);self.assertTrue(all(n=='input-send-event' for n,a in calls))
        keys=[e['data']['key']['data'] for _,a in calls for e in a['events'] if e['type']=='key']
        self.assertIn('minus',keys);self.assertNotIn('-',keys)
        with self.assertRaisesRegex(ValueError,'secondary-closed'):self.exercise(close_proof=False)
        with self.assertRaisesRegex(ValueError,'primary-restored'):self.exercise(restore=False)

    def test_window_moves_to_peer_monitor_and_returns_before_lifecycle(self):
        result,calls=self.exercise(multiple=True)
        self.assertTrue(result['verified']);self.assertTrue(result['monitor_transfer'])
        self.assertEqual(result['last_sequence'],70)

if __name__=='__main__':unittest.main()
