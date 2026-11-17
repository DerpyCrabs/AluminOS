import sys
from pathlib import Path
import unittest
import tempfile
import json
from unittest.mock import Mock,patch
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'xtask'))
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import browser_profile
from browser_profile import shutdown_events,validate_shutdown,verify_pixels

class ProfileQualification(unittest.TestCase):
    def test_pending_usb_probe_precedes_shutdown_command(self):
        import usb_input
        qmp=Mock();trace=Mock();directory=Mock();log=Mock();directory.__truediv__=Mock(return_value=log)
        log.read_text.return_value='\n'.join(self.lines())
        def prepare(*args):qmp.call.assert_not_called()
        with patch.object(usb_input,'prepare_storage_shutdown',side_effect=prepare) as probe:
            browser_profile.shutdown(qmp,trace,directory,100)
        probe.assert_called_once()
        qmp.call.assert_called_once_with('input-send-event',{'events':shutdown_events()})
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
    def test_final_capture_reads_serial_after_shutdown(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory=Path(temporary)
            (directory/'https').mkdir()
            (directory/'https/ext4-profile-result.json').write_text('{}')
            (directory/'serial.log').write_text('before shutdown')
            (directory/'trace').mkdir()
            retained=[{'sequence':1,'kind':'gpu-capture-start'},{'sequence':2,'kind':'gpu-presented'}]
            (directory/'trace/events.jsonl').write_text('\n'.join(json.dumps(row) for row in retained))
            def stop(*args):
                (directory/'serial.log').write_text('final shutdown snapshot')
                return {'verified':True}
            def command(name,args=None):
                if name=='memsave':
                    (directory/'profile-final-scanout.bin').write_bytes(b'pixels')
            qmp=Mock();qmp.call.side_effect=command
            trace=Mock();trace.events=retained[1:] # The ring has overwritten the frame's beginning.
            with patch.object(browser_profile,'navigate'), \
                 patch.object(browser_profile,'wait_for_result'), \
                 patch.object(browser_profile.ext4_profile,'verify_result'), \
                 patch.object(browser_profile,'shutdown',side_effect=stop), \
                 patch.object(browser_profile,'final_snapshot_descriptor',return_value={}) as descriptor, \
                 patch.object(browser_profile,'capture_arguments',return_value={}), \
                 patch.object(browser_profile,'verify_snapshot'), \
                 patch.object(browser_profile,'verify_pixels',return_value={'verified':True}):
                result=browser_profile.run(qmp,trace,directory,'a'*32,'write',{'view':1,'bounds':(0,0,100,100)},100)
            descriptor.assert_called_once_with('final shutdown snapshot',retained)
            self.assertEqual(trace.collect.call_count,2)
            self.assertTrue(all(call.kwargs=={'force':True} for call in trace.collect.call_args_list))
            self.assertTrue(result['pixels']['verified'])
            self.assertTrue((directory/'browser-profile.json').is_file())
    def test_runtime_shutdown_sends_once_and_waits_for_all_owners(self):
        qmp=Mock();trace=Mock();directory=Mock();log=Mock()
        directory.__truediv__=Mock(return_value=log)
        log.read_text.side_effect=['\n'.join(self.lines()[:2]),'\n'.join(self.lines())]
        with patch.object(browser_profile.time,'monotonic',return_value=1),patch.object(browser_profile.time,'sleep'):
            result=browser_profile.shutdown(qmp,trace,directory,100)
        self.assertTrue(result['verified'])
        qmp.call.assert_called_once_with('input-send-event',{'events':shutdown_events()})
        trace.collect.assert_called_once()

    def test_http_success_waits_for_page_image_in_completed_gpu_frame(self):
        rows=[dict(sequence=11,kind='gpu-paint-image',view=7,operation=2,detail=42),
              dict(sequence=12,kind='gpu-source-image',view=0,operation=3,detail=42),
              dict(sequence=13,kind='gpu-presented',view=0,operation=3,detail=100)]
        self.assertFalse(browser_profile.page_presented(rows[:2],7,10))
        self.assertFalse(browser_profile.page_presented(rows,8,10))
        self.assertFalse(browser_profile.page_presented(rows,7,11))
        self.assertTrue(browser_profile.page_presented(rows,7,10))
        with tempfile.TemporaryDirectory() as temporary:
            directory=Path(temporary);(directory/'https').mkdir()
            (directory/'https/ext4-profile-result.json').write_text('{}')
            (directory/'serial.log').write_text('AluminOS: current-browser title=EXT4 profile read verified\n')
            trace=Mock();trace.sequence=10
            def collect():
                trace.events=rows[:trace.collect.call_count+1]
            trace.collect.side_effect=collect
            with patch.object(browser_profile.ext4_profile,'verify_result'),patch.object(browser_profile.time,'monotonic',return_value=1),patch.object(browser_profile.time,'sleep'):
                browser_profile.wait_for_result(trace,directory,'a'*32,'read',7,100,10)
            self.assertEqual(trace.collect.call_count,2)

    def test_runtime_shutdown_cannot_accept_gpu_stop_or_expired_deadline(self):
        qmp=Mock();directory=Mock();log=Mock();directory.__truediv__=Mock(return_value=log)
        log.read_text.return_value='\n'.join(self.lines()[:2])
        with patch.object(browser_profile.time,'monotonic',return_value=10):
            with self.assertRaisesRegex(ValueError,'did not complete'):
                browser_profile.shutdown(qmp,Mock(),directory,5)

    def test_page_success_requires_scanout_pixels_inside_actual_window(self):
        descriptor=dict(format='BGRA8',width=120,height=120,pitch=480,bytes=57600)
        pixels=bytes((0x40,0x80,0,0xff))*14400
        result=verify_pixels(pixels,descriptor,(10,10,100,100))
        self.assertTrue(result['verified']);self.assertEqual(len(result['points']),9)
        bad=bytearray(pixels);x,y=result['points'][0];bad[y*480+x*4]=0
        with self.assertRaises(ValueError):verify_pixels(bad,descriptor,(10,10,100,100))
        with self.assertRaises(ValueError):verify_pixels(pixels,descriptor,(100,10,100,100))

if __name__=='__main__':unittest.main()
