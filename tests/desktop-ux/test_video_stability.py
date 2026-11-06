import unittest
from browser_video_stability import measurements,validate_hardware,validate_fullscreen
from browser_video import MARKS

class Stability(unittest.TestCase):
    def data(self):
        frames=[dict(media_ns=i*10**9//60,retirement_observed_ns=10**9+i*10**9//60,
                     video=i,audio_advancing=True,observed_av_lag_ns=40000000) for i in range(10800)]
        serial='\n'.join(f'AluminOS: browser-native video-memory ns={i*10**9} heap=100000 mapped=200000 sysmem=300000 vram=400000' for i in range(1,182))
        return dict(frames=frames,media_duration_ns=179983333333,distinct_decoded_frames=10800),serial
    def test_continuous_clock_and_memory_plateau(self):
        data,serial=self.data();out=measurements(data,serial)
        self.assertTrue(out['verified']);self.assertEqual(len(out['windows']),16)
        self.assertEqual(out['av_lag_drift_ns'],0)
    def test_rejects_drift_skipped_frames_and_growth(self):
        for kind in ('drift','lag','frames','growth','silent-clock','missing-memory','short'):
            data,serial=self.data()
            if kind=='drift':
                for row in data['frames']:row['observed_av_lag_ns']+=row['media_ns']//5000
            if kind=='lag':
                for row in data['frames']:row['observed_av_lag_ns']=-120000000
            if kind=='frames':data['frames']=[r for r in data['frames'] if r['video']%10]
            if kind=='growth':serial='\n'.join(line.replace('vram=400000','vram=500000') if int(line.split('ns=')[1].split()[0])>170*10**9 else line for line in serial.splitlines())
            if kind=='silent-clock':data['frames'][6000]['audio_advancing']=False
            if kind=='missing-memory':serial=''
            if kind=='short':data['media_duration_ns']=4*10**9
            with self.subTest(kind=kind):
                try:out=measurements(data,serial)
                except ValueError:continue
                self.assertFalse(out['verified'])
    def test_fullscreen_waits_for_first_completed_frame_then_rejects_exit(self):
        rows=[]
        def emit(kind,operation=0,detail=0):rows.append(dict(sequence=len(rows)+1,guest_ns=len(rows)+1,kind=kind,view=4,operation=operation,detail=detail))
        def layout(identity,w,h):
            emit('layout-begin',identity,1);emit('layout-window',0,(w<<32)|h);emit('layout-end',identity,4)
        emit('user-mark',MARKS['fullscreen-entered']);layout(1,800,600);layout(2,1920,1080)
        emit('user-mark',MARKS['ended'])
        self.assertEqual(len(validate_fullscreen(rows,dict(view=4),{0:dict(rectangle=(0,0,1920,1080))})['fullscreen']),1)
        rows.pop();layout(3,800,600);emit('user-mark',MARKS['ended'])
        with self.assertRaises(ValueError):validate_fullscreen(rows,dict(view=4),{0:dict(rectangle=(0,0,1920,1080))})
    def test_requires_one_uninterrupted_decoder_and_audio_stream(self):
        source='AluminOS: VIDEO native-decoder closed frames=10800 backend=nvk upload=0\nAluminOS: AUDIO HDA closed submitted=8648192 nonzero=17200000 played=8648192 rate=48000 stopped=true healthy=true\n'
        self.assertEqual(validate_hardware(source)['decoded_frames'],10800)
        for bad in (source+source,source.replace('frames=10800','frames=240'),source.replace('healthy=true','healthy=false'),source.replace('upload=0','upload=1')):
            with self.assertRaises(ValueError):validate_hardware(bad)

if __name__=='__main__':unittest.main()
