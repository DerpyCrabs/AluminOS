"""Source-only controls: synthetic files/owned peers, no guest or backend."""
import json
import os
from pathlib import Path
import subprocess
import socket
import tempfile
import threading
import time
import unittest
from types import SimpleNamespace
from unittest.mock import Mock,patch
import arm
import flow
import strict_stop as stop


class Admission(unittest.TestCase):
    def setup_plan(self,root):
        source=root/'source/tests/desktop-ux';source.mkdir(parents=True)
        for name in stop.SOURCE_NAMES:(source/name).write_text(name)
        for name in stop.ROOT_SOURCES:
            path=root/'source'/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(name)
        backend=root/'backend';backend.mkdir();(backend/'inputs.json').write_text('{}')
        runtime=root/'runtime';runtime.mkdir();(runtime/'manifest.json').write_text('{}')
        image=root/'image.json';image.write_text('{}')
        invocation=dict(image=str(image),backend=str(backend),runtime=str(runtime),output=str(root/'out'),width=1920,height=1080,cpus=4,stages=None)
        files=[p for p in root.rglob('*') if p.is_file()]
        plan=dict(schema=1,kind='standalone-reserve-functional',strict_stop=True,required_stages=list(stop.STAGES),
                  invocation=invocation,files=[dict(path=str(p),sha256=stop.digest(p)) for p in files])
        return source,invocation,plan
    def admit(self,root,source,invocation,plan):
        path=root/'plan.json';path.write_text(json.dumps(plan))
        return stop.admit(path,stop.digest(path),invocation,source)
    def test_positive_exact_closed_metadata(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source,invocation,plan=self.setup_plan(root)
            state=self.admit(root,source,invocation,plan)
            self.assertTrue(state.enabled);self.assertFalse(state.stopped)
    def test_absent_and_ambient_preserve_default(self):
        with patch.dict(os.environ,{'ALUMINOS_STRICT_STOP':'1','ALUMINOS_STRICT_STOP_PLAN':'/untrusted'}):
            self.assertFalse(stop.admit(None,None,{},'.').enabled)
    def test_wronghash_malformed_and_partial_arguments(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source,invocation,plan=self.setup_plan(root)
            path=root/'plan.json';path.write_text('{bad')
            for value,checksum in [(path,'0'*64),(path,stop.digest(path)),(None,'0'*64),(path,None)]:
                with self.subTest(value=value,checksum=checksum),self.assertRaises((ValueError,TypeError)):
                    stop.admit(value,checksum,invocation,source)
    def test_bad_contract_inputs_and_missing_source_rejected(self):
        changes=[lambda p:p.update(strict_stop=False),lambda p:p.update(schema=True),
                 lambda p:p.update(kind='pair'),lambda p:p.update(extra=1),
                 lambda p:p['required_stages'].pop(),lambda p:p['invocation'].update(width=1024),
                 lambda p:p['files'].pop(),lambda p:p['files'].append(p['files'][0]),
                 lambda p:p['files'][0].update(sha256='0'*64)]
        for change in changes:
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary);source,invocation,plan=self.setup_plan(root)
                invocation=invocation.copy();change(plan)
                with self.assertRaises(ValueError):self.admit(root,source,invocation,plan)
    def test_symlink_and_duplicate_metadata_keys_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source,invocation,plan=self.setup_plan(root)
            path=root/'plan.json';path.write_text(json.dumps(plan));link=root/'link';link.symlink_to(path)
            with self.assertRaises(ValueError):stop.admit(link,stop.digest(path),invocation,source)
            path.write_text('{"schema":1,"schema":1}')
            with self.assertRaisesRegex(ValueError,'duplicate'):stop.admit(path,stop.digest(path),invocation,source)
    def test_bad_admission_prevents_children_and_output_creation(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            with patch.object(arm,'_run_flow') as execute,patch.object(arm.sys,'stderr'),self.assertRaises(ValueError) as caught:
                arm.run_flow(root/'image',root/'backend',root/'runtime',root/'output',strict_stop_plan=root/'missing',strict_stop_plan_sha256='0'*64)
            execute.assert_not_called();self.assertFalse((root/'output').exists())
            receipt=caught.exception.strict_stop_receipt
            self.assertTrue(receipt['diagnostic_attempted']);self.assertFalse(receipt['whole_gate_passed'])
            self.assertIn('unavailable',receipt['diagnostic']['result']['error'])


class FlowStop(unittest.TestCase):
    def instance(self,enabled=True):
        instance=flow.Flow.__new__(flow.Flow);instance.stop=stop.StopState(enabled)
        instance.s=SimpleNamespace(call=Mock(),serial=lambda:'',alive=lambda:True,requests=lambda:'')
        instance.results=[];instance.windows={};instance.uncertain=set();instance.foreground=None
        instance.now=lambda:123;instance.save=Mock()
        return instance
    def test_first_failure_all_classes_blocks_next_stage_and_input(self):
        for error in [ValueError('helper'),RuntimeError('native fatal'),RuntimeError('product'),TimeoutError('timeout'),KeyboardInterrupt('unhandled')]:
            with self.subTest(error=error):
                instance=self.instance();instance.stage('initial',Mock(side_effect=error))
                following=Mock();instance.stage('launcher',following)
                following.assert_not_called();self.assertFalse(instance.results[-1]['invoked'])
                with self.assertRaises(stop.Stopped):instance.event([])
                instance.s.call.assert_not_called();self.assertIn(str(error),instance.stop.primary['error'])
    def test_default_continues_stages_and_input_after_failure(self):
        instance=self.instance(False);first=Mock(side_effect=ValueError('old'));next_stage=Mock(return_value={})
        instance.stage('initial',first);instance.stage('launcher',next_stage);instance.event([])
        next_stage.assert_called_once();instance.s.call.assert_called_once_with('input-send-event',{'events':[]})
        self.assertFalse(instance.stop.stopped)
    def test_pending_readiness_valueerror_not_terminal_until_deadline(self):
        instance=self.instance();instance.observe_admitted=Mock();instance.snapshot=Mock(return_value=((1,1,b'123'),1))
        instance.oracle_cost=[];predicate=Mock(side_effect=[ValueError('not painted'),True])
        with patch.object(flow.time,'monotonic',side_effect=[0,0]):instance.wait('paint',predicate,10)
        self.assertFalse(instance.stop.stopped);self.assertEqual(predicate.call_count,2)
        with patch.object(flow.time,'monotonic',side_effect=[0,11]),self.assertRaises(TimeoutError):
            instance.wait('paint',Mock(side_effect=ValueError('still pending')),10)
        self.assertIn('TimeoutError',instance.stop.primary['error'])
    def test_text_finally_never_closes_after_exception_default_still_does(self):
        for enabled in (True,False):
            with self.subTest(enabled=enabled),tempfile.TemporaryDirectory() as temporary:
                instance=self.instance(enabled);instance.library=Path(temporary);(instance.library/'arm-notes.txt').write_bytes(b'old')
                instance.open_file=Mock(return_value={'view':3});instance.body=lambda v:(0,0,100,100);instance.frame=None
                instance.click=Mock(side_effect=RuntimeError('edit failure'));instance.close=Mock()
                with self.assertRaisesRegex(RuntimeError,'edit failure'):instance.text()
                self.assertEqual(instance.close.call_count,0 if enabled else 1)
                self.assertEqual(instance.stop.stopped,enabled)
    def test_audio_finally_does_not_close_failed_body(self):
        with tempfile.TemporaryDirectory() as temporary:
            instance=self.instance();instance.out=Path(temporary);instance.s.run=temporary
            instance.open_file=Mock(return_value={'view':4});instance.close=Mock();instance.action=Mock()
            with patch.object(flow.oracle,'file_digest',side_effect=RuntimeError('failed audio')):
                # Existing stat failure in the body is also terminal before finally.
                with self.assertRaises(OSError):instance.audio()
            instance.close.assert_not_called();self.assertTrue(instance.stop.stopped)
    def test_unexpected_audio_parser_exception_stops_before_open_in_strict_mode(self):
        with tempfile.TemporaryDirectory() as temporary:
            instance=self.instance();instance.out=Path(temporary);instance.s.run=temporary
            (instance.out/'audio.wav').write_bytes(b'invalid existing prefix');instance.open_file=Mock()
            with patch.object(flow.oracle,'wave_prefix',side_effect=RuntimeError('unexpected parser failure')):
                with self.assertRaisesRegex(RuntimeError,'unexpected parser failure'):instance.audio()
            instance.open_file.assert_not_called();self.assertTrue(instance.stop.stopped)
    def test_cleanup_stops_after_first_close_default_keeps_order(self):
        for enabled in (True,False):
            instance=self.instance(enabled);instance.windows={1:{},2:{},3:{}};instance.root=1
            instance.close=Mock(side_effect=RuntimeError('retirement stalled'))
            result=instance.cleanup()
            self.assertEqual(instance.close.call_count,1 if enabled else 2)
            self.assertFalse(result[0]['closed'])
            if enabled:self.assertTrue(result[1]['blocked'])
    def test_partial_cleanup_return_latches_failure(self):
        instance=self.instance();instance.stage('cleanup',lambda:[{'closed':False}])
        self.assertTrue(instance.stop.stopped);self.assertEqual(instance.results[0]['status'],'blocked')
    def test_row_fallback_has_no_recovery_keys_in_strict_mode(self):
        instance=self.instance();instance.focus=Mock();instance.row=Mock(side_effect=ValueError('rows ambiguous'))
        instance.press=Mock()
        with self.assertRaises(ValueError):instance.activate_row(3,'path')
        instance.press.assert_not_called();self.assertTrue(instance.stop.stopped)
    def test_run_marks_all_remaining_required_stages_without_invoking(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);instance=self.instance();instance.out=root
            instance.save=lambda:(root/'result.json').write_text(json.dumps({'stages':instance.results}))
            methods=['initial','launcher','browse','geometry','png','text','audio','clipboard','browser','google','cleanup']
            for name in methods:setattr(instance,name,Mock(return_value={}))
            instance.initial.side_effect=ValueError('first stage')
            with patch.object(flow,'Flow',return_value=instance):result=flow.run(None,None,None,None)
            for name in methods[1:]:getattr(instance,name).assert_not_called()
            self.assertEqual(len(result['stages']),12)
            receipt=instance.stop.receipt();self.assertFalse(receipt['all_required_passed'])
            self.assertTrue(all(not r['invoked'] for r in receipt['required_stages'][1:]))


class Lifecycle(unittest.TestCase):
    def test_stage_success_never_substitutes_for_owned_cleanup(self):
        state=stop.StopState(True);state.stages={name:{'status':'passed','invoked':True} for name in stop.STAGES}
        self.assertTrue(state.receipt()['all_required_passed']);self.assertFalse(state.receipt()['whole_gate_passed'])
        state.session_cleanup_passed=True;state.host_cleanup_passed=True
        self.assertTrue(state.receipt()['whole_gate_passed'])
        state.teardown_error(OSError('close'),'owned.close')
        self.assertFalse(state.receipt()['whole_gate_passed'])
    def session(self,root):
        session=arm.Session.__new__(arm.Session);session.stop=stop.StopState(True)
        session.run=root;session.run_created=True;session.closed=False;session.mode_peer=None;session.files=[]
        session.adapter=Mock();session.process=Mock(pid=999999999,returncode=0)
        session.process.poll.return_value=None
        return session
    def test_defensive_session_input_guard_before_transport(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));session.stop.fail(ValueError('original'),'stage')
            with self.assertRaises(stop.Stopped):session.call('input-send-event',{'events':[]})
            session.adapter.call.assert_not_called();self.assertEqual(session.stop.primary['where'],'stage')
    def test_diagnostic_once_before_quit_flag_before_call_and_error_preserved(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));events=[]
            session.stop.fail(ValueError('original'),'stage')
            def diagnose(stages):
                self.assertTrue(session.stop.diagnostic_attempted);events.append('diagnostic')
                session.diagnose_strict();raise TimeoutError('diagnostic failed')
            session.diagnose_failure=Mock(side_effect=diagnose)
            session.adapter.call.side_effect=lambda name,args:(events.append(name) or {})
            session.adapter.close.side_effect=OSError('close failed')
            session.process.wait.side_effect=lambda **kw:events.append('reap')
            session.close();session.close()
            self.assertEqual(events,['diagnostic','quit','reap']);session.diagnose_failure.assert_called_once()
            self.assertIn('original',session.stop.primary['error']);self.assertIn('diagnostic failed',session.stop.diagnostic['error'])
            self.assertIn('close failed',str(session.stop.teardown_errors))
    def test_missing_peer_records_unavailable_and_reaps_without_connection(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));session.adapter=None;session.stop.fail(ValueError('bad'),'preflight')
            with patch.object(arm.socket,'socket') as connect:session.close()
            connect.assert_not_called();session.process.wait.assert_called_once()
            self.assertIn('unavailable',session.stop.diagnostic['result']['error'])
    def test_partial_startup_peer_socket_is_closed_even_when_adapter_close_raises(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));peer=Mock()
            session.adapter=SimpleNamespace(stream=None,socket=peer,call=Mock(side_effect=AttributeError('partial handshake')),
                                            close=Mock(side_effect=AttributeError('no stream')))
            session.stop.fail(ValueError('handshake failed'),'startup');session.close()
            peer.close.assert_called_once();session.process.wait.assert_called_once()
            self.assertIn('unavailable',session.stop.diagnostic['result']['error'])
            self.assertIn('handshake failed',session.stop.primary['error'])
    def test_constructor_exception_diagnoses_before_owned_cleanup_and_preserves_original(self):
        events=[];state=stop.StopState(True)
        def start(session,*args):raise ValueError('preflight broke')
        def close(session):
            self.assertTrue(session.stop.stopped)
            session.stop.diagnose_once(lambda:events.append('diagnose'));events.append('reap')
        with patch.object(arm.Session,'_start',start),patch.object(arm.Session,'close',close),self.assertRaisesRegex(ValueError,'preflight broke'):
            arm.Session(None,None,None,None,stop=state)
        self.assertEqual(events,['diagnose','reap'])
        self.assertTrue(all(not row['invoked'] for row in state.receipt()['required_stages']))
    def test_context_unhandled_exception_diagnoses_before_close(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));events=[]
            session.diagnose_failure=Mock(side_effect=lambda stages:events.append('diagnose'))
            session.process.wait.side_effect=lambda **kw:events.append('reap')
            with self.assertRaisesRegex(RuntimeError,'context error'):
                with session:raise RuntimeError('context error')
            self.assertEqual(events,['diagnose','reap']);self.assertIn('context error',session.stop.primary['error'])
    def test_stage_return_failure_diagnoses_without_context_exception(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));instance=FlowStop().instance();instance.stop=session.stop
            session.diagnose_failure=Mock(return_value={'registers':'retained'})
            with session:instance.stage('cleanup',lambda:[{'closed':False}])
            session.diagnose_failure.assert_called_once();self.assertTrue(session.stop.diagnostic_attempted)
            self.assertIn('incomplete',session.stop.primary['error'])
    def test_constructor_after_peer_preflight_failure_uses_peer_before_reap(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);events=[];adapter=Mock();process=Mock(pid=999999999,returncode=0)
            process.poll.return_value=None;process.wait.side_effect=lambda **kw:events.append('reap')
            adapter.call.side_effect=lambda name,args:(events.append(name) or {})
            def start(session,*args):
                session.run=root;session.run_created=True;session.adapter=adapter;session.process=process
                raise ValueError('KVM preflight')
            with patch.object(arm.Session,'_start',start),self.assertRaisesRegex(ValueError,'KVM preflight'):
                arm.Session(None,None,None,None,stop=stop.StopState(True))
            self.assertEqual(events,['human-monitor-command','quit','reap'])
            receipt=json.loads((root/'strict-stop.json').read_text())
            self.assertIn('KVM preflight',receipt['primary']['error'])
    def test_real_owned_partial_reply_deadline_once_then_reap(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=self.session(Path(temporary));peer,server=socket.socketpair();peer.settimeout(10)
            adapter=flow.Session.__new__(flow.Session);adapter.socket=peer;adapter.stream=peer.makefile('rwb');adapter.sequence=0
            session.adapter=adapter;observed=[]
            def reply():
                with server:
                    server.settimeout(5)
                    with server.makefile('rwb',buffering=0) as wire:
                        observed.append(json.loads(wire.readline()));wire.write(b'{"return":"partial')
                        observed.append(wire.read(1))
            worker=threading.Thread(target=reply,daemon=True);worker.start()
            session.stop.fail(ValueError('original stage'),'stage')
            started=time.monotonic()
            with patch.object(arm.socket,'socket',side_effect=AssertionError('no second peer')):session.close();session.close()
            elapsed=time.monotonic()-started;worker.join(timeout=1)
            self.assertFalse(worker.is_alive());self.assertGreaterEqual(elapsed,2.9);self.assertLess(elapsed,4.5)
            self.assertEqual([r['execute'] for r in observed if isinstance(r,dict)],['human-monitor-command'])
            self.assertEqual(observed[-1],b'');self.assertIsNone(session.adapter)
            self.assertIn('original stage',session.stop.primary['error'])
            self.assertIn('deadline',session.stop.diagnostic['result']['error']);session.process.wait.assert_called_once()
    def test_run_flow_preflight_no_session_retains_original_and_unavailable(self):
        state=stop.StopState(True)
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            def fail_owned(*args,**kwargs):
                state.output_created=True
                raise RuntimeError('bad preflight')
            with patch.object(stop,'admit',return_value=state),patch.object(arm,'_run_flow',side_effect=fail_owned),self.assertRaisesRegex(RuntimeError,'bad preflight'):
                arm.run_flow(root/'image',root/'backend',root/'runtime',root)
            receipt=json.loads((root/'strict-stop.json').read_text())
            self.assertIn('bad preflight',receipt['primary']['error']);self.assertIn('unavailable',receipt['diagnostic']['result']['error'])
    def test_preexisting_output_and_run_are_never_written_on_preflight_failure(self):
        state=stop.StopState(True)
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            with patch.object(stop,'admit',return_value=state),patch.object(arm,'ignored',side_effect=lambda p:Path(p)),self.assertRaises(FileExistsError):
                arm.run_flow(root/'image',root/'backend',root/'runtime',root)
            self.assertEqual(list(root.iterdir()),[])
            with patch.object(arm,'ignored',side_effect=lambda p:Path(p)),self.assertRaises(FileExistsError):
                arm.Session(root,root,root,root,stop=stop.StopState(True))
            self.assertEqual(list(root.iterdir()),[])
    def test_default_run_flow_has_no_new_argument_or_sequence(self):
        with patch.object(arm,'_run_flow',return_value='legacy') as execute:
            self.assertEqual(arm.run_flow('/image','/backend','/runtime','/output'),'legacy')
        execute.assert_called_once_with('/image','/backend','/runtime','/output',1920,1080,cpus=4,stages=None)

if __name__=='__main__':unittest.main()
