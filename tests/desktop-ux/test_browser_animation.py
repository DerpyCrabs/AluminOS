import unittest
from unittest.mock import patch
import subprocess
from pathlib import Path
import tempfile
import browser_animation as a

class Animation(unittest.TestCase):
    def test_navigation_uses_balanced_keys_and_exact_normal_url(self):
        held=set();text='';first=True
        for packet in a.navigation_packets():
            for event in packet:
                data=event['data'];key=data['key']['data']
                if data['down']:
                    self.assertNotIn(key,held);held.add(key)
                    if key not in ('ctrl','shift'):
                        if first:self.assertEqual((held,key),({'ctrl','l'},'l'));first=False
                        elif key=='ret':self.assertEqual(text,a.URL)
                        else:text+=(':' if key=='semicolon' and 'shift' in held else { 'dot':'.','slash':'/','minus':'-'}.get(key,key))
                else:self.assertIn(key,held);held.remove(key)
            self.assertFalse(held)
        self.assertEqual(text,a.URL)
    def test_stop_uses_actual_window_extent_and_requires_acknowledgement(self):
        packets=a.stop_packets(dict(bounds=(100,80,400,300),extent=(800,600)))
        self.assertEqual(packets[0][0]['data']['value'],round(300*32767/799))
        self.assertEqual([e['data']['down'] for e in packets[-1]],[True,False])
        rows=self.rows();stop=dict(sequence=41,guest_ns=5000,kind='user-mark',view=1,operation=a.STOPPED,detail=0)
        self.assertEqual(a.validate_stopped(rows+[stop]),41)
        for bad in [rows,rows+[stop,stop],rows+[dict(stop,sequence=2)]]:
            with self.assertRaises(ValueError):a.validate_stopped(bad)

    def test_actual_fixture_stops_raf_without_late_mutation_or_duplicate_ack(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/browser-animation-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent))
        script=out/'stop.cjs'
        script.write_text(r'''const fs=require('fs'),vm=require('vm'),assert=require('assert');
let queued=[],marks=[],listener,paints=0;
const style=new Proxy({}, {set(target,key,value){if(key==='background')paints++;target[key]=value;return true;}});
const context={document:{createElement(){return {style,remove(){}}},body:{append(){}}},
 performance:{mark(name){marks.push(name)},clearMarks(){}},
 requestAnimationFrame(callback){queued.push(callback)},
 window:{addEventListener(name,callback){assert.equal(name,'keydown');listener=callback}}};
vm.runInNewContext(fs.readFileSync(process.argv[2],'utf8'),context);
for(let i=0;i<3;i++)queued.shift()();
assert.equal(paints,3);assert.equal(queued.length,1);
listener({key:'F7',preventDefault(){}});queued.shift()();
listener({key:'F7',preventDefault(){}});
assert.equal(paints,3);assert.equal(queued.length,0);
assert.equal(marks.filter(x=>x==='aluminos.peer.pulse').length,3);
assert.equal(marks.filter(x=>x==='aluminos.peer.stopped').length,1);
''')
        subprocess.run(['node',str(script),str(root/'tests/desktop-ux/fixtures/window-progress.js')],check=True,cwd=out)

    def test_stop_waits_for_page_click_before_keyboard(self):
        interaction=dict(bounds=(100,80,400,300),extent=(800,600))
        calls=[]
        class Qmp:
            def call(self,name,packet):calls.append(packet)
        reads=iter(['old','old','old input-dispatch command=ViewPointer { window: Some(WindowId(NodeId(3))), configure: 0, kind: 1, x: 200, y: 114, button: 1, buttons: 0, modifiers: 0, dx: 0, dy: 0 } result=Ok(Completed)'])
        def serial():
            self.assertEqual(len(calls),0 if not calls else 2)
            return next(reads)
        with patch.object(a.time,'sleep'):
            a.stop(Qmp(),interaction,serial)
        self.assertEqual(len(calls),3)
        self.assertEqual(calls[-1]['events'][0]['data']['key']['data'],'f7')
        calls.clear()
        with patch.object(a.time,'sleep'),patch.object(a.time,'monotonic',side_effect=[0,11]):
            with self.assertRaisesRegex(ValueError,'not acknowledged'):
                a.stop(Qmp(),interaction,lambda:'')
        self.assertEqual(len(calls),2)

    def test_navigation_keeps_a_bounded_observation_ring_complete(self):
        from collections import deque
        ring=deque(maxlen=4);observed=[];sequence=0
        class Qmp:
            def call(self,name,packet):
                nonlocal sequence
                sequence+=1;ring.append(sequence)
        def collect():
            observed.extend(ring);ring.clear()
        with patch.object(a.time,'sleep'):
            a.navigate(Qmp(),collect)
        collect()
        self.assertGreater(sequence,ring.maxlen)
        self.assertEqual(observed,list(range(1,sequence+1)))

    def rows(self):
        return [dict(sequence=i+1,guest_ns=i*100,kind='user-mark' if i%2==0 else 'content-presented',view=1,operation=a.PULSE if i%2==0 else i,detail=0) for i in range(40)]
    def test_execution_and_publication_are_both_required_across_interval(self):
        rows=self.rows();interval=dict(first_presentation_sequence=1,last_presentation_sequence=40)
        result=a.summarize(rows,interval);self.assertEqual(result['raf_callbacks'],20);self.assertEqual(result['browser_publications'],20)
        for bad in [rows[:20]+[dict(r,view=2) for r in rows[20:]], [dict(r,kind='input') if r['kind']=='content-presented' else r for r in rows],rows[:5]+rows[6:]]:
            with self.assertRaises(ValueError):a.summarize(bad,interval)
if __name__=='__main__':unittest.main()
