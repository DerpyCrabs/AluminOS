import json
from pathlib import Path
import tempfile
import unittest
import flow
import userflow
import run_x86
import arm
import socket
from unittest.mock import Mock, patch
import oracle
from test_listing_ready import scene, BOUNDS

class Userflow(unittest.TestCase):
    def test_native_replay_uses_same_worker_counter_delta(self):
        counters=(192000,192000,383360)
        self.assertEqual(flow.audio.native_cycle_delta(7,counters,None),counters)
        self.assertEqual(flow.audio.native_cycle_delta(7,tuple(x*2 for x in counters),(7,counters)),counters)
        self.assertEqual(flow.audio.native_cycle_delta(8,counters,(7,counters)),counters)
        with self.assertRaises(ValueError):flow.audio.native_cycle_delta(7,(0,0,0),(7,counters))

    def test_open_file_accepts_cached_resource_but_requires_new_view_and_content(self):
        instance=flow.Flow.__new__(flow.Flow)
        instance.fresh_explorer=Mock(return_value=7)
        instance.s=Mock();instance.s.serial.return_value='old';instance.s.requests.return_value='GET /api/file/arm-tone.wav status=200'
        instance.identify=Mock(return_value=9);instance.activate_row=Mock()
        predicate=Mock(return_value=True)
        def action(name,view,send,ready,**options):
            with patch.object(oracle,'launches',return_value=[{'view':9}]):
                self.assertTrue(ready(None,'oldnew',''))
                predicate.return_value=False
                self.assertFalse(ready(None,'oldnew',''))
                predicate.return_value=True
            with patch.object(oracle,'launches',return_value=[]):
                self.assertFalse(ready(None,'oldnew',''))
            return {}
        instance.action=action
        instance.open_file('arm-tone.wav','audio-open',predicate)

    def test_audio_retirement_releases_only_cycle_owned_explorers(self):
        instance=flow.Flow.__new__(flow.Flow)
        instance.windows={5:{}}
        next_view=iter(range(7,23,2))
        def audio_cycle():
            instance.windows[next(next_view)]={}
            return {'qualified':True}
        instance.audio=Mock(side_effect=audio_cycle)
        instance.close=Mock(side_effect=lambda view:instance.windows.pop(view))
        with tempfile.TemporaryDirectory() as output:
            instance.out=Path(output)
            results=instance.audio_retirement()
            self.assertEqual(len(results),8)
            self.assertEqual(instance.audio.call_count,8)
            self.assertEqual(instance.close.call_count,8)
            self.assertEqual(set(instance.windows),{5})
            self.assertEqual(len(json.loads((instance.out/'audio-retirement.json').read_text())),8)

    def test_shared_runtime_requires_reuse_and_actual_document_collection(self):
        serial='derp-runtime ready host=4 surfaces=0\n'
        serial+='derp-runtime mounted host=4 view=5\nShell retirement collected view=5\n'
        serial+='derp-runtime mounted host=4 view=7\nShell retirement collected view=7\n'
        self.assertEqual(flow.validate_shared_runtime(serial,[5,7]),{'host':4,'released_views':[5,7]})
        with self.assertRaisesRegex(ValueError,'bootstrap fetched'):
            flow.validate_shared_runtime(serial,[5,7],'GET /desktop-surface.html status=200')
        for broken in (serial.replace('host=4 view=7','host=6 view=7'),
                       serial.replace('Shell retirement collected view=7','Shell retirement cancel view=7'),
                       serial+'derp-runtime ready host=6 surfaces=0\n',
                       serial+'derp-runtime mounted host=4 view=7\n'):
            with self.assertRaises(ValueError):flow.validate_shared_runtime(broken,[5,7])

    def test_launch_accepts_cached_listing_but_requires_new_window_and_rendered_rows(self):
        instance=flow.Flow.__new__(flow.Flow)
        instance.open_launcher=Mock();instance.action_serial_offset=0
        instance.windows={7:{}};instance.rows_rendered=Mock(return_value=True)
        def action(name,view,send,ready,**options):
            with patch.object(oracle,'launches',return_value=[7]),patch.object(oracle,'focused_bounds',return_value=BOUNDS):
                self.assertTrue(ready(scene(),'new launch',''))
                instance.rows_rendered.return_value=False
                self.assertFalse(ready(scene(),'new launch',''))
                instance.rows_rendered.return_value=True
            with patch.object(oracle,'launches',return_value=[]):
                self.assertFalse(ready(scene(),'','HTTP response is insufficient'))
            self.assertEqual(options['semantic_kind'],1)
            return {'view':7}
        instance.action=action
        self.assertEqual(instance.launcher(),{'view':7})

    def test_shell_creation_does_not_authorize_input_before_controls_are_presented(self):
        frame=Mock(presented_layout={'controls':{}})
        self.assertFalse(flow.Flow.desktop_ready(frame,'shell-start status=0'))
        frame.presented_layout={'controls':{3:(0,0,100,40)}}
        self.assertFalse(flow.Flow.desktop_ready(frame,''))
        self.assertTrue(flow.Flow.desktop_ready(frame,'shell-start status=0'))

    def test_subset_uses_existing_runner_and_does_not_expand_default(self):
        self.assertEqual(flow.stage_subset('userflow'),('initial','userflow','cleanup'))
        self.assertNotIn('userflow',flow.stage_subset(None))

    def test_measured_flow_rejects_guest_without_observation_support(self):
        instance=flow.Flow.__new__(flow.Flow);instance.trace=Mock()
        instance.trace.collect.return_value=None
        with self.assertRaisesRegex(ValueError,'observation support'):instance.userflow()

    def test_correlated_frame_failure_cannot_be_hidden_by_a_later_screenshot(self):
        instance=flow.Flow.__new__(flow.Flow);instance.s=Mock()
        instance.s.serial.return_value='';instance.s.alive.return_value=True
        instance.observe_admitted=Mock();instance.snapshot=Mock(return_value=('frame',1))
        instance.now=lambda:1;instance.oracle_cost=[]
        with self.assertRaisesRegex(RuntimeError,'correlated frame failed'):
            instance.wait('image-open',lambda *args:False,frame_ready=True)
        instance.snapshot.assert_called_once_with('image-open',immediate=True)

    def test_parent_navigation_arrow_does_not_count_as_a_file(self):
        width,height,data=scene();pixels=bytearray(data)
        for y in range(140,158):
            for x in range(36,48):pixels[(y*width+x)*3:(y*width+x)*3+3]=bytes((160,160,160))
        self.assertEqual(len(oracle.row_centers((width,height,bytes(pixels)),oracle.body_bounds(BOUNDS))),2)

    def test_gateway_admission_reuses_retired_connection_not_live_listener(self):
        self.assertIs(arm.require_port,run_x86.require_port)
        with socket.socket() as listener:
            listener.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
            listener.bind(('127.0.0.1',0));port=listener.getsockname()[1];listener.listen()
            with self.assertRaises(OSError):run_x86.require_port(port,True)
            with socket.create_connection(('127.0.0.1',port)) as client:
                connection,_=listener.accept()
                connection.shutdown(socket.SHUT_WR)
                self.assertEqual(client.recv(1),b'')
                connection.close()
        run_x86.require_port(port,True)

    def test_audio_pcm_checks_do_not_require_a_visual_content_revision(self):
        with tempfile.TemporaryDirectory(dir=flow.ROOT/'target') as directory:
            root=Path(directory);(root/'vm/flow').mkdir(parents=True)
            (root/'vm/flow/result.json').write_text(json.dumps({'target':'x86_64','stages':[]}))
            (root/'gateway.log').write_text('')
            rows=[{'action_id':name,'name':name,'sent_ns':1,'phase':'finished','status':'passed'}
                  for name in ('image-open','audio-open','audio-play-output')]
            (root/'vm/flow/actions.jsonl').write_text(''.join(json.dumps(r)+'\n' for r in rows))
            def timing(action,*args):
                return {'valid':True,'input_to_scanout_ms':10 if action['name']=='image-open' else None}
            with patch.object(userflow.guest_timing,'summarize',side_effect=timing):
                self.assertTrue(userflow.summarize(root)['measurement_passed'])
            with patch.object(userflow.guest_timing,'summarize',return_value={'valid':True,'input_to_scanout_ms':None}):
                self.assertFalse(userflow.summarize(root)['measurement_passed'])

    def test_failed_actions_never_enter_latency_statistics(self):
        with tempfile.TemporaryDirectory(dir=flow.ROOT/'target') as directory:
            root=Path(directory);(root/'vm/flow').mkdir(parents=True)
            (root/'vm/flow/result.json').write_text(json.dumps({'target':'x86_64','stages':[{'stage':'flow','status':'failed'}]}))
            rows=[{'action_id':'a','name':'image-open','sent_ns':1000000,'phase':'finished','status':'passed','capture_ns':9000000,'qmp_accepted_ns':2000000,'action_to_content_upper_ms':8},
                  {'action_id':'b','name':'image-open','sent_ns':10000000,'phase':'finished','status':'blocked','capture_ns':20000000,'action_to_content_upper_ms':10}]
            (root/'vm/flow/actions.jsonl').write_text(''.join(json.dumps(r)+'\n' for r in rows))
            request={'start_ns':3000000,'headers_ns':4000000,'end_ns':5000000,'complete':True}
            (root/'gateway.log').write_text('DERP GET /old status=200\nDERP-TIMING '+json.dumps(request)+'\n')
            value=userflow.summarize(root)
            self.assertEqual(value['groups']['image-open']['n'],1)
            self.assertEqual(value['groups']['image-open']['failed'],1)
            self.assertEqual(value['actions'][0]['max_backend_headers_ms'],1)
            self.assertEqual(value['actions'][0]['last_response_to_capture_ms'],4)
            self.assertIsNone(value['actions'][1]['content_upper_ms'])
            request['headers_ns']=6000000
            (root/'gateway.log').write_text('DERP-TIMING '+json.dumps(request)+'\n')
            with self.assertRaises(ValueError):userflow.summarize(root)

if __name__=='__main__':unittest.main()
