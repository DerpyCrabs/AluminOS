import sys
import unittest
import json
import tempfile
from types import SimpleNamespace
from unittest.mock import patch
from browser_scroll import run
from scanout_drag import point_events
from pathlib import Path
from browser_scroll import validate,verify_final_pixels,wheel_packets,MARKS,NAMES
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'xtask'))
from https_fixture import browser_scroll_page

class ScrollQualification(unittest.TestCase):
    def events(self):
        rows=[]
        for i,name in enumerate(NAMES):
            rows.append(dict(sequence=2*i+1,guest_ns=100+i*2,kind='user-mark',view=1,operation=MARKS[name],detail=0))
            rows.append(dict(sequence=2*i+2,guest_ns=101+i*2,kind='content-presented',view=1,operation=42,detail=0))
        return rows
    def test_scroll_extremes_require_ordered_completed_publications(self):
        rows=self.events();self.assertEqual(validate(rows)['presentations'],[2,4,6,8])
        for bad in [rows[:-1],rows[1:],rows+[rows[0]],rows[:3]+rows[4:]]:
            with self.assertRaises(ValueError):validate(bad)
        wrong=self.events();wrong[2]['operation'],wrong[4]['operation']=wrong[4]['operation'],wrong[2]['operation']
        with self.assertRaises(ValueError):validate(wrong)
        wrong=self.events();wrong[3]['view']=2
        with self.assertRaises(ValueError):validate(wrong)
    def test_final_pixels_follow_actual_output_and_window_extents(self):
        for width,height in [(320,240),(900,600)]:
            d=dict(width=width,height=height,pitch=width*4,bytes=width*height*4,format='BGRA8')
            interaction=dict(bounds=[16,40,width-32,height-56],extent=[width,height])
            data=bytes((0xb0,0x40,0x20,0xff))*(width*height)
            result=verify_final_pixels(data,d,interaction);self.assertEqual(len(result['points']),9)
            self.assertTrue(verify_final_pixels(data,d,dict(bounds=interaction['bounds'],extent=[width*2,height]))['verified'])
            bad=bytearray(data);x,y=result['points'][0];bad[y*d['pitch']+x*4]=0
            with self.assertRaises(ValueError):verify_final_pixels(bad,d,interaction)
            with self.assertRaises(ValueError):verify_final_pixels(data[:-4],d,interaction)
            with self.assertRaises(ValueError):verify_final_pixels(data,d,dict(bounds=interaction['bounds'],extent=[1,1]))
    def test_navigation_uses_new_page_identity_and_rejects_cross_page_stages(self):
        rows=self.events()
        for row in rows: row['view']=4
        self.assertEqual(validate(rows)['page_id'],4)
        rows[2]['view']=1
        with self.assertRaises(ValueError):validate(rows)
    def test_scroll_run_parks_cursor_outside_final_page_samples(self):
        calls=[]
        qmp=SimpleNamespace(call=lambda name,args:calls.append((name,args)))
        trace=SimpleNamespace(events=self.events(),collect=lambda **kwargs:None)
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);(directory/'trace').mkdir()
            (directory/'trace/events.jsonl').write_text(''.join(json.dumps(e)+'\n' for e in self.events()))
            with patch('browser_scroll.navigate'):
                run(qmp,trace,dict(bounds=[32,72,1856,1152],extent=[1920,1280]),directory)
        self.assertEqual(calls[-1],('input-send-event',{'events':point_events(0,0,[1920,1280])}))

    def test_wheel_packets_release_each_button(self):
        for direction in ('up','down'):
            packets=wheel_packets(direction)
            self.assertEqual([p['data']['down'] for p in packets],[True,False])
            self.assertEqual({p['data']['button'] for p in packets},{'wheel-'+direction})
        with self.assertRaises(ValueError):wheel_packets('left')
if __name__=='__main__':unittest.main()
