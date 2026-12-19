import unittest
from gpu_samples import summarize,snapshot_descriptor,final_snapshot_descriptor,verify_snapshot,capture_arguments,validate_outputs

class GPUObservations(unittest.TestCase):
    def frame(self,frame=1,ns=100,stamp=900,upload=4096):
        return [dict(sequence=i+1,guest_ns=ns+offset,kind=kind,view=0,operation=frame,detail=detail)
                for i,(kind,offset,detail) in enumerate([
                    ('gpu-capture-start',0,int(frame==1)),('gpu-encode-start',5,0),('gpu-submitted',20,0),
                    ('gpu-upload-bytes',50,upload),('gpu-textures',50,3),('gpu-draws',50,7),('gpu-presented',50,stamp)])]
    def descriptor(self,**changes):
        values=dict(frame=1,address='0xffff800000100000',width=1,height=1,pitch=4,size=4,hash='4d25767f9dce13f5');values.update(changes)
        return ('AluminOS: browser-native gpu-capture frame={frame} virtual={address} width={width} height={height} pitch={pitch} bytes={size} hash={hash}').format(**values)+'\nAluminOS: browser-native gpu-scanout shell=2 pixels=1 verified=1'
    def test_gpu_costs_and_raw_display_clock_are_separate(self):
        r=summarize(self.frame()+self.frame(2,200,1900,0));f=r['frames'][0]
        self.assertEqual((f['capture_ns'],f['encode_upload_ns'],f['retirement_observation_ns']),(5,15,30))
        self.assertEqual(r['outputs']['0']['observed_interval_ns']['max'],100)
        self.assertEqual(r['outputs']['0']['gpu_delta_ticks']['max'],1000)
        self.assertEqual(r['outputs']['0']['zero_upload_frames'],1)
        self.assertEqual(r['outputs']['0']['uploaded_bytes'],4096)
    def test_optional_gpu_timestamps_are_paired_and_distinct_from_display_wait(self):
        rows=self.frame()
        def timing(kind,value):return dict(sequence=8,guest_ns=149,kind=kind,view=0,operation=1,detail=value)
        rows[3:3]=[timing('gpu-render-ns',4),timing('gpu-scanout-copy-ns',2)]
        result=summarize(rows);frame=result['frames'][0]
        self.assertEqual((frame['gpu_render_ns'],frame['gpu_scanout_copy_ns'],frame['retirement_observation_ns']),(4,2,30))
        self.assertEqual(result['outputs']['0']['hardware_timestamp_frames'],1)
        self.assertEqual(summarize(self.frame())['outputs']['0']['hardware_timestamp_frames'],0)
        self.assertIsNone(summarize(self.frame())['outputs']['0']['gpu_render_ns'])
        for bad in [self.frame()+[timing('gpu-render-ns',4)],rows+[timing('gpu-render-ns',4)]]:
            with self.assertRaises(ValueError):summarize(bad)
        rows[3]['detail']=-1
        with self.assertRaises(ValueError):summarize(rows)

    def test_copy_counters_distinguish_cached_textures_from_missing_samples(self):
        rows=self.frame(upload=0)
        self.assertIsNone(summarize(rows)['outputs']['0']['copied_pixels'])
        cached=dict(rows[3],kind='gpu-cached-textures',detail=2)
        pixels=dict(rows[3],kind='gpu-copied-pixels',detail=4608)
        frame=summarize(rows+[cached,pixels])['frames'][0]
        self.assertEqual((frame['cached_textures'],frame['textures'],frame['copied_pixels'],frame['upload_bytes']),
                         (2,3,4608,0))
        for bad in ([cached],[pixels],[dict(cached,detail=4),pixels],[cached,dict(pixels,detail=0)]):
            with self.assertRaises(ValueError):summarize(rows+bad)

    def test_outputs_keep_independent_clocks_and_frame_sequences(self):
        primary=self.frame()+self.frame(2,200,1900,0)
        secondary=[dict(row,view=1) for row in self.frame(1,10,5)+self.frame(2,60,505,0)]
        result=summarize(primary+secondary)
        self.assertEqual(result['outputs']['0']['observed_interval_ns']['max'],100)
        self.assertEqual(result['outputs']['1']['observed_interval_ns']['max'],50)
        self.assertEqual(result['outputs']['1']['missing_frames'],0)
        self.assertEqual([f['output'] for f in result['frames']],[0,0,1,1])

    def test_every_configured_monitor_must_present_independently(self):
        serial='AluminOS: browser-native gpu-output index=0 x=0 y=0 width=1920 height=1280\nAluminOS: browser-native gpu-output index=1 x=1920 y=0 width=2560 height=1600'
        serial+='\nAluminOS: browser-native gpu-output-mode index=0 display=0x200 head=0 width=1920 height=1280 refresh-millihz=60000 pixel-clock-hz=156000000 htotal=2000 vtotal=1300\nAluminOS: browser-native gpu-output-mode index=1 display=0x400 head=1 width=2560 height=1600 refresh-millihz=119998 pixel-clock-hz=536920000 htotal=2720 vtotal=1645'
        serial+='\nAluminOS: shell-display index=0 id=2199023255552 x=0 y=0 width=1920 height=1280 refresh-millihz=60000\nAluminOS: shell-display index=1 id=4398046511105 x=1920 y=0 width=2560 height=1600 refresh-millihz=119998'
        rows=self.frame()+self.frame(2,200,1900)
        secondary=[dict(r,view=1) for r in rows]
        timing=summarize(rows+secondary)
        proof=validate_outputs(serial,timing)
        self.assertEqual(proof['outputs'][1]['rectangle'],[1920,0,2560,1600])
        self.assertEqual(proof['outputs'][1]['completed_frames'],2)
        self.assertEqual(proof['outputs'][1]['programmed_mode']['refresh_millihz'],119998)
        for bad in [serial.replace('119998','120000'),serial.replace('head=1','head=0'),serial.replace('htotal=2720','htotal=2560'),serial.split('\nAluminOS: browser-native gpu-output-mode')[0]]:
            with self.assertRaises(ValueError):validate_outputs(bad,timing)
        for bad in ['',serial+'\n'+serial,serial.replace('x=1920','x=1919'),serial.replace('index=1','index=2')]:
            with self.assertRaises(ValueError):validate_outputs(bad,timing)
        for bad in [summarize(rows),summarize(rows+secondary[:7])]:
            with self.assertRaises(ValueError):validate_outputs(serial,bad)
        for bad in [serial.split('\nAluminOS: shell-display')[0],serial.replace('id=4398046511105','id=4398046511104'),
                    serial.replace('height=1600 refresh-millihz=119998','height=1600 refresh-millihz=60000'),
                    serial+'\n'+serial.splitlines()[-1]]:
            with self.assertRaises(ValueError):validate_outputs(bad,timing)

    def test_partial_and_missing_frames_remain_visible(self):
        r=summarize(self.frame()+self.frame(2,200,1900)[:-1]+self.frame(3,300,2900))
        self.assertEqual(len(r['incomplete']),1);self.assertEqual(len(r['frames']),2)
        self.assertEqual(r['outputs']['0']['missing_frames'],1)
        self.assertIsNone(r['outputs']['0']['observed_interval_ns'])
        for rows in [self.frame()*2,self.frame()+self.frame(2,200,800)]:
            with self.assertRaises(ValueError):summarize(rows)
        rows=self.frame();rows[-1]['guest_ns']=1
        with self.assertRaises(ValueError):summarize(rows)
    def test_snapshot_is_authenticated_completed_startup_readback(self):
        d=snapshot_descriptor(self.descriptor(),self.frame());verify_snapshot(bytes(4),d)
        self.assertEqual(d['virtual'],0xffff800000100000)
        args=capture_arguments(d,'readback.bin')
        self.assertLess(args['val'],0);self.assertEqual(args['val']&0xffffffffffffffff,d['virtual'])
        self.assertEqual(args['cpu-index'],0)
        self.assertIn('not current screen',d['scope'])
        secondary=[dict(row,view=1) for row in self.frame()]
        self.assertEqual(snapshot_descriptor(self.descriptor(),self.frame()+secondary),d)
        for serial in [self.descriptor()+'\n'+self.descriptor(),self.descriptor(frame=2),self.descriptor(pitch=3),
                       self.descriptor(size=8),self.descriptor(width=0),self.descriptor(address='0x100000'),self.descriptor().replace('pixels=1','pixels=2')]:
            with self.assertRaises(ValueError):snapshot_descriptor(serial,self.frame())
        with self.assertRaises(ValueError):snapshot_descriptor(self.descriptor(),self.frame()[:-1])
        with self.assertRaises(ValueError):verify_snapshot(bytes(3),d)
        with self.assertRaises(ValueError):verify_snapshot(b'bad!',d)

    def test_final_snapshot_requires_last_retirement_and_ordered_shutdown(self):
        capture=self.descriptor(frame=2).splitlines()[0].replace('gpu-capture ','gpu-final-capture ')
        stopped='AluminOS: browser-native gpu-compositor stopped buffers=12 bytes=65536 pending=0'
        verified='AluminOS: browser-native gpu-stop-qualification completed owner=alive'
        serial='\n'.join([capture,stopped,verified])
        events=self.frame()+self.frame(2,200,1900)
        d=final_snapshot_descriptor(serial,events);verify_snapshot(bytes(4),d)
        self.assertEqual(d['frame'],2)
        secondary=[dict(row,view=1) for row in self.frame()+self.frame(2,200,1900)+self.frame(3,300,2900)]
        self.assertEqual(final_snapshot_descriptor(serial,events+secondary),d)
        self.assertIn('requires inspection',d['scope'])
        for bad in [capture,serial+'\n'+capture,'\n'.join([stopped,capture,verified]),serial.replace('pending=0','pending=1')]:
            with self.assertRaises(ValueError):final_snapshot_descriptor(bad,events)
        for bad in [events[:-1],events+self.frame(3,300,2900)]:
            with self.assertRaises(ValueError):final_snapshot_descriptor(serial,bad)

    def test_native_capture_requires_shell_and_completed_gpu_output(self):
        serial=self.descriptor().splitlines()[0].replace('gpu-capture ','gpu-native-capture ')
        shell=dict(sequence=0,guest_ns=90,kind='content-presented',view=2,operation=1,detail=0)
        events=[shell]+self.frame()
        d=snapshot_descriptor(serial,events);verify_snapshot(bytes(4),d)
        self.assertIn('no CPU scene oracle comparison',d['scope'])
        for rows in [self.frame(),[dict(shell,view=1)]+self.frame(),events[:-1]]:
            with self.assertRaises(ValueError):snapshot_descriptor(serial,rows)
        with self.assertRaises(ValueError):snapshot_descriptor(serial+'\n'+serial,events)

if __name__=='__main__':unittest.main()
