import unittest
import json
import tempfile
from pathlib import Path
from browser_video import MARKS,NAMES,MIN_FRAMES,FIXTURE,validate,validate_recording,verify_final_pixels,validate_hardware,validate_fullscreen

class VideoTests(unittest.TestCase):
    def test_hardware_requires_full_native_output_and_close(self):
        line=f'AluminOS: VIDEO native-decoder closed frames={MIN_FRAMES} backend=vulkan upload=0'
        audio='\nAluminOS: AUDIO HDA closed submitted=384000 nonzero=192000 played=384000 rate=48000 stopped=true healthy=true'
        self.assertFalse(validate_hardware(line,require_hda=False)["hda_verified"])
        with self.assertRaises(ValueError):validate_hardware(line)
        line+=audio
        self.assertEqual(validate_hardware(line)['closed_decoder_frames'],[MIN_FRAMES])
        for bad in ('',line.replace(str(MIN_FRAMES),str(MIN_FRAMES-1)),line.replace(str(MIN_FRAMES),str(FIXTURE['frames'])),line.replace('vulkan','software'),line.replace('upload=0','upload=1'),line.replace('nonzero=192000','nonzero=0'),line.replace('played=384000','played=1'),line.replace('stopped=true','stopped=false'),line.replace('healthy=true','healthy=false'),line+audio.replace('healthy=true','healthy=false')):
            with self.assertRaises(ValueError):validate_hardware(bad)
    def test_fullscreen_requires_completed_output_geometry_and_restore(self):
        rows=[]
        def emit(kind,view=2,operation=0,detail=0):
            rows.append(dict(sequence=len(rows)+1,guest_ns=len(rows)+1,kind=kind,view=view,operation=operation,detail=detail))
        def layout(identity,bounds):
            x,y,w,h=bounds
            emit('layout-begin',operation=identity,detail=1)
            emit('layout-window',view=4,operation=(x<<32)|y,detail=(w<<32)|h)
            emit('layout-end',operation=identity,detail=4)
        original=(32,50,800,600);output=(1920,0,1280,720)
        emit('user-mark',view=4,operation=MARKS['fullscreen-entered']);layout(1,output)
        emit('user-mark',view=4,operation=MARKS['ended'])
        emit('user-mark',view=4,operation=MARKS['fullscreen-exited']);layout(2,original)
        interaction=dict(view=4,bounds=original)
        self.assertEqual(validate_fullscreen(rows,interaction,{1:dict(rectangle=output)})['fullscreen'][0]['output'],1)
        for events,rectangle in [(rows[:-1],output),(rows,original),(rows,(1920,0,1280,684))]:
            with self.assertRaises(ValueError):validate_fullscreen(events,interaction,{1:dict(rectangle=rectangle)})
    def events(self):
        rows=[]
        for name in NAMES:
            rows.append(dict(kind='user-mark',view=4,operation=MARKS[name],sequence=len(rows)+1))
            rows.append(dict(kind='content-presented',view=4,sequence=len(rows)+1))
            if name=='resumed':rows.append(dict(kind='content-presented',view=4,sequence=len(rows)+1))
        return rows
    def test_requires_real_ordered_media_progress_and_publications(self):
        events=self.events();self.assertEqual(validate(events)['publications'],2)
        self.assertEqual(validate(events)['page_id'],4)
        mixed=self.events();mixed[0]['view']=99
        with self.assertRaises(ValueError):validate(mixed)
        for bad in (events[2:],events+events[:1],events+[dict(kind='user-mark',view=1,operation=MARKS['error'],sequence=9)],
                    [e for e in events if e['kind']=='user-mark']):
            with self.assertRaises(ValueError):validate(bad)
        events[0]['sequence']=99
        with self.assertRaises(ValueError):validate(events)
    def test_fullscreen_change_event_may_follow_play_promise(self):
        events=self.events()
        entered=next(e for e in events if e.get('operation')==MARKS['fullscreen-entered'])
        playing=next(e for e in events if e.get('operation')==MARKS['playing'])
        entered['sequence'],playing['sequence']=playing['sequence'],entered['sequence']
        self.assertEqual(validate(events)['page_id'],4)
        entered['sequence']=next(e['sequence'] for e in events if e.get('operation')==MARKS['ended'])+1
        with self.assertRaises(ValueError):validate(events)
    def test_requires_controls_and_new_publications_after_seek(self):
        events=self.events()
        self.assertEqual(validate(events)['resumed_publications'],2)
        for name in ('paused','seeking','seeked','resumed','replay-ended'):
            with self.assertRaises(ValueError):validate([e for e in events if e.get('operation')!=MARKS[name]])
        resumed=next(e['sequence'] for e in events if e.get('operation')==MARKS['resumed'])
        with self.assertRaises(ValueError):validate([e for e in events if e['kind']=='user-mark' or e['sequence']<resumed])
    def test_recording_retains_stages_evicted_from_latest_ring(self):
        events=self.events()
        with self.assertRaises(ValueError):validate(events[-8:])
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory)/'events.jsonl'
            path.write_text(''.join(json.dumps(e)+'\n' for e in events))
            self.assertEqual(validate_recording(path)['stages'],list(NAMES))
    def test_pixels_require_decoded_final_quadrants(self):
        width,height=1280,720;data=bytearray(width*height*4)
        descriptor=dict(format='BGRA8',bytes=len(data),width=width,height=height,pitch=width*4)
        interaction=dict(final_bounds=(0,0,width,height),extent=(width*2,height))
        for (dx,dy),rgb in zip(((40,30),(240,30),(40,150),(240,150)),FIXTURE['final_rgb']):
            offset=(dy*4)*width*4+(dx*4)*4;data[offset:offset+4]=bytes((*reversed(rgb),255))
        self.assertTrue(verify_final_pixels(data,descriptor,interaction)['verified'])
        data[(30*4)*width*4+(40*4)*4]=255
        with self.assertRaises(ValueError):verify_final_pixels(data,descriptor,interaction)

if __name__=='__main__':unittest.main()
