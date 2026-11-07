import sys
from pathlib import Path
import unittest
from unittest.mock import Mock,patch
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'xtask'))
import browser_profile
from browser_profile import shutdown_events,validate_shutdown,verify_pixels

class ProfileQualification(unittest.TestCase):
    def lines(self):
        return ['AluminOS: browser-native system-shutdown requested',
                'AluminOS: browser-native gpu-compositor stopped buffers=0 bytes=0 pending=0',
                'AluminOS: browser-native ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes=30 flushes=12',
                'AluminOS: browser-native system-shutdown completed']
    def test_qemu_exit_or_gpu_stop_alone_does_not_prove_filesystem_shutdown(self):
        rows=self.lines()
        self.assertTrue(validate_shutdown('\n'.join(rows))['verified'])
        for bad in [rows[:-1],rows[:2],rows[:2]+rows[3:],rows+[rows[-1]],rows[::-1],
                    [line.replace('dirty=0','dirty=1') for line in rows]]:
            with self.subTest(rows=bad),self.assertRaises(ValueError):validate_shutdown('\n'.join(bad))
    def test_navigation_resumes_the_paused_scanout_capture(self):
        qmp=Mock();trace=Mock()
        def navigation(*args,**kwargs):
            qmp.call.assert_called_once_with('cont')
            raise RuntimeError('navigation reached')
        with patch.object(browser_profile,'navigate',side_effect=navigation):
            with self.assertRaisesRegex(RuntimeError,'navigation reached'):
                browser_profile.run(qmp,trace,Path('/owned'),'a'*32,'write',{},100)
    def test_shutdown_uses_real_keyboard_and_releases_modifiers(self):
        events=shutdown_events()
        self.assertEqual([(e['data']['key']['data'],e['data']['down']) for e in events],
                         [('ctrl',True),('alt',True),('delete',True),('delete',False),('alt',False),('ctrl',False)])
    def test_page_success_requires_scanout_pixels_inside_actual_window(self):
        descriptor=dict(format='BGRA8',width=120,height=120,pitch=480,bytes=57600)
        pixels=bytes((0x40,0x80,0,0xff))*14400
        result=verify_pixels(pixels,descriptor,(10,10,100,100))
        self.assertTrue(result['verified']);self.assertEqual(len(result['points']),9)
        bad=bytearray(pixels);x,y=result['points'][0];bad[y*480+x*4]=0
        with self.assertRaises(ValueError):verify_pixels(bad,descriptor,(10,10,100,100))
        with self.assertRaises(ValueError):verify_pixels(pixels,descriptor,(100,10,100,100))

if __name__=='__main__':unittest.main()
