import unittest
from browser_video_stability import measurements,validate_hardware,validate_fullscreen
from browser_video import MARKS

class Stability(unittest.TestCase):
    def data(self, seconds=180):
        frames=[dict(media_ns=i*10**9//60,retirement_observed_ns=10**9+i*10**9//60,
                     video=i,audio_advancing=True,observed_av_lag_ns=40000000) for i in range(seconds*60)]
        serial='\n'.join(f'AluminOS: browser-native video-memory ns={i*10**9} heap=100000 mapped=200000 sysmem=300000 vram=400000' for i in range(1,seconds+2))
        return dict(frames=frames,media_duration_ns=frames[-1]['media_ns'],distinct_decoded_frames=len(frames)),serial
    def test_continuous_clock_and_memory_plateau(self):
        data,serial=self.data();out=measurements(data,serial)
        self.assertTrue(out['verified']);self.assertEqual(len(out['windows']),16)
        self.assertEqual(out['av_lag_drift_ns'],0)
    def test_five_minutes_requires_memory_coverage_between_endpoints(self):
        data,serial=self.data(300)
        result=measurements(data,serial,300)
        self.assertTrue(result['verified'])
        self.assertEqual(len(result['windows']),28)
        gap='\n'.join(line for line in serial.splitlines()
                      if not 135*10**9<=int(line.split('ns=')[1].split()[0])<140*10**9)
        with self.assertRaisesRegex(ValueError,'insufficient memory observations'):
            measurements(data,gap,300)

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

    def test_physical_usb_requires_completed_transfers_and_continuous_clock(self):
        source = ('AluminOS: VIDEO native-decoder closed frames=18000 backend=vulkan upload=0\n'
                  'AluminOS: browser-native USB audio timing periods=30000 first_submit_ns=1 last_complete_ns=300000000001 max_idle_ns=0 underruns=0 restarts=0 first_restart_packets=0 clock=transfer\n'
                  'AluminOS: browser-native USB audio closed submitted=14400000 completed=14400000 nonzero=28000000 result=0 clock=transfer\n')
        self.assertEqual(validate_hardware(source,300,'usb')['audio_played'],14400000)
        drained=source.replace('underruns=0','underruns=1').replace('first_restart_packets=0','first_restart_packets=0 first_empty_packets=Some(300000)')
        validate_hardware(drained,300,'usb')
        for bad in (drained.replace('Some(300000)','Some(299999)'),drained.replace('restarts=0','restarts=1'),source.replace('underruns=0','underruns=1'),source.replace('completed=14400000','completed=1440')):
            with self.assertRaises(ValueError):validate_hardware(bad,300,'usb')

if __name__=='__main__':unittest.main()
