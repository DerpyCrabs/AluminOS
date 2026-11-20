"""Owned pre-cont CPU identity and terminal sampler controls; no guest/services."""
from contextlib import contextmanager
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock,patch

spec=importlib.util.spec_from_file_location('sampling_arm',Path(__file__).with_name('arm.py'))
arm=importlib.util.module_from_spec(spec);spec.loader.exec_module(arm)
metrics=getattr(arm,'metrics',None)
if metrics is None:
    # Let the predecessor reach its actual missing-global constructor defect;
    # loading a test reference must not install the missing arm.metrics global.
    metric_spec=importlib.util.spec_from_file_location('sampling_reference_metrics',Path(__file__).with_name('metrics.py'))
    metrics=importlib.util.module_from_spec(metric_spec);metric_spec.loader.exec_module(metrics)
ROOT=Path(__file__).resolve().parents[2]
ARCHIVE=ROOT/'target/sampling-controls'


def stat(pid,start=100,user=10,system=2,state='S'):
    fields=[state]+['0']*21
    for index,value in [(11,user),(12,system),(17,1),(19,start),(20,8192),(21,4)]:fields[index]=str(value)
    return f'{pid} (owned (qemu) task) '+' '.join(fields)+'\n'


class Sampling(unittest.TestCase):
    def setUp(self):
        ARCHIVE.mkdir(parents=True,exist_ok=True)
        self.root=Path(tempfile.mkdtemp(prefix='case-',dir=ARCHIVE))
        self.proc=self.root/'proc'
        (self.proc/'101/task/202').mkdir(parents=True)
        (self.proc/'101/stat').write_text(stat(101))
        (self.proc/'101/task/202/stat').write_text(stat(202,200))
        (self.proc/'stat').write_text('cpu 100 1 10 1000 1 0 0 0\n')
        (self.proc/'loadavg').write_text('0.0 0.0 0.0 1/1 101\n')
    def sampler(self,name='metrics',threads=(202,),pid=101):
        return metrics.Sampler(pid,self.root/(name+'.jsonl'),threads,proc=self.proc)
    def test_dormant_constructor_binds_raw_identities_and_brackets(self):
        sampler=self.sampler();self.assertIsNone(sampler.worker)
        self.assertEqual(sampler.thread_identities,{202:200})
        raw=json.loads((self.root/'metrics.admission.json').read_text())
        self.assertEqual(raw['process'],stat(101));self.assertEqual(raw['tasks']['202'],stat(202,200))
        self.assertLessEqual(raw['read_start_ns'],raw['read_end_ns'])
        row=sampler._sample();self.assertEqual(row['raw_process_stat'],stat(101))
        self.assertEqual(row['raw_vcpu_stats']['202'],stat(202,200))
        self.assertEqual(row['read_end_ns']-row['read_start_ns'],row['probe_read_ns'])
    def test_teardown_failure_cannot_replace_an_existing_workload_error(self):
        for failure in ('join','summary'):
            with self.subTest(failure=failure):
                sampler=self.sampler('teardown-'+failure)
                sampler.worker=Mock();sampler.worker.is_alive.return_value=failure=='join'
                if failure=='summary':sampler.output.with_suffix('.summary.json').mkdir()
                primary=ValueError('original workload failure')
                with patch.object(metrics.Sampler,'__enter__',return_value=sampler):
                    with self.assertRaises(ValueError) as caught:
                        with sampler:raise primary
                self.assertIs(caught.exception,primary)
                self.assertTrue(sampler.cleanup_error)
                with self.assertRaises((RuntimeError,IsADirectoryError)):
                    sampler.__exit__(None,None,None)
    def test_noninteger_duplicate_and_nonpositive_identities_rejected(self):
        for index,threads in enumerate([(True,),('202',),(202.0,),(0,),(-1,),(2**31,),(202,202)]):
            with self.subTest(threads=threads),self.assertRaises(ValueError):self.sampler(str(index),threads)
        for pid in [True,'101',0,-1,2**31]:
            with self.subTest(pid=pid),self.assertRaises(ValueError):self.sampler('pid',pid=pid)
    def test_missing_foreign_zero_start_or_dead_admission_retains_raw(self):
        task=self.proc/'101/task/202/stat'
        for index,value in enumerate([None,stat(999,200),stat(202,0),stat(202,200,state='Z')]):
            if value is None:task.unlink()
            else:task.write_text(value)
            with self.subTest(value=value),self.assertRaises((ValueError,FileNotFoundError)):self.sampler(str(index))
            raw=json.loads((self.root/f'{index}.admission.json').read_text());self.assertIn('error',raw)
            self.assertEqual(raw['tasks'].get('202'),value)
    def test_process_and_thread_reuse_dead_state_and_counter_regression(self):
        process=self.proc/'101/stat';task=self.proc/'101/task/202/stat'
        changes=[(process,stat(101,101)),(process,stat(999)),(task,stat(202,201)),
                 (task,stat(999,200)),(task,stat(202,200,state='T')),
                 (process,stat(101,user=9)),(task,stat(202,200,user=9))]
        for index,(path,text) in enumerate(changes):
            process.write_text(stat(101));task.write_text(stat(202,200))
            sampler=self.sampler(str(index));sampler._sample();path.write_text(text)
            with self.subTest(text=text),self.assertRaises(ValueError):sampler._sample()
            self.assertEqual(len(sampler.samples),1)
    def test_first_sample_compares_counters_to_precont_admission(self):
        for index,name in enumerate(['101/stat','101/task/202/stat']):
            sampler=self.sampler('first-'+str(index));path=self.proc/name
            original=path.read_text();path.write_text(stat(101 if index==0 else 202,100 if index==0 else 200,user=9))
            with self.assertRaisesRegex(ValueError,'counter regressed'):sampler._sample()
            self.assertEqual(sampler.samples,[]);path.write_text(original)
    def test_invalid_read_bracket_is_terminal(self):
        sampler=self.sampler()
        with patch.object(metrics.time,'monotonic_ns',side_effect=[100,90]),self.assertRaisesRegex(ValueError,'clock regressed'):
            sampler._sample()
        self.assertEqual(sampler.samples,[])
    def test_worker_error_retains_failed_raw_and_blocks_next_input_and_exit(self):
        sampler=self.sampler();(self.proc/'101/task/202/stat').write_text(stat(202,201))
        sampler._run()
        self.assertIn('identity changed',sampler.error)
        rows=[json.loads(line) for line in sampler.output.read_text().splitlines()]
        self.assertEqual(rows[-1]['failed_sample']['raw_vcpu_stats']['202'],stat(202,201))
        with self.assertRaises(RuntimeError),sampler.input_guard():self.fail('input admitted')
        sampler.worker=Mock();sampler.worker.is_alive.return_value=False
        with self.assertRaises(RuntimeError):sampler.__exit__(None,None,None)
        self.assertIn('identity changed',json.loads((self.root/'metrics.summary.json').read_text())['error'])
        # Earlier primary exceptions are not replaced by sampler failure on unwind.
        sampler.__exit__(ValueError,ValueError('first'),None)
    def test_output_open_error_is_terminal_even_before_first_sample(self):
        sampler=self.sampler();sampler.output.write_text('existing output')
        sampler._run();self.assertIn('FileExistsError',sampler.error)
        self.assertEqual(sampler.output.read_text(),'existing output')
        self.assertTrue((self.root/'metrics.failure.json').exists())
        with self.assertRaises(RuntimeError),sampler.input_guard():pass
    def test_worker_only_starts_on_enter_and_joins_normally(self):
        sampler=self.sampler();self.assertIsNone(sampler.worker)
        sampled=threading.Event();original=sampler._sample
        def once():
            row=original();sampled.set();return row
        with patch.object(sampler,'_sample',side_effect=once):
            with sampler:
                self.assertTrue(sampled.wait(2));self.assertTrue(sampler.worker.is_alive())
            self.assertFalse(sampler.worker.is_alive())
        self.assertIsNone(sampler.error)
        with self.assertRaises(RuntimeError):sampler.__enter__()
    def test_sampling_error_and_input_are_serialized(self):
        sampler=self.sampler();entered=threading.Event();done=threading.Event()
        def publish():
            entered.set()
            with sampler.health:sampler.error='terminal'
            done.set()
        with sampler.input_guard():
            thread=threading.Thread(target=publish);thread.start();self.assertTrue(entered.wait(1))
            self.assertFalse(done.wait(.02))
        self.assertTrue(done.wait(1));thread.join(1)
        with self.assertRaises(RuntimeError),sampler.input_guard():pass


class SessionConstruction(unittest.TestCase):
    @contextmanager
    def construct(self,cpus=None,strict=True):
        # Short AF_UNIX namespace; preserve generated mock receipts in ignored archive.
        directory=Path(tempfile.mkdtemp(prefix='al-sm-'))
        runtime=directory/'runtime';runtime.mkdir();(runtime/'manifest.json').write_text(json.dumps({'architecture':'aarch64','files':{}}))
        (runtime/'VARS.fd').write_bytes(b'vars');run=directory/'vm';http=directory/'http.log';http.touch()
        events=[];created=[];real_sampler=metrics.Sampler
        process=Mock();process.pid=os.getpid();process.returncode=0;process.poll.return_value=None
        def wait(**kwargs):events.append('reap');process.poll.return_value=0;return 0
        process.wait.side_effect=wait
        def spawn(*args,**kwargs):(run/'qmp.sock').touch();return process
        actual_cpus=[{'cpu-index':0,'thread-id':threading.get_native_id()}] if cpus is None else cpus
        class Adapter:
            def __init__(self,configuration):self.configuration=configuration
            def call(self,name,args=None):
                events.append(name)
                if name=='query-kvm':return {'enabled':True,'present':True}
                if name=='query-status':return {'status':'paused','running':False}
                if name=='query-cpus-fast':return actual_cpus
                if name=='cont':
                    self_test.assertEqual(len(created),1);self_test.assertIsNone(created[0].worker)
                    self_test.assertTrue((run/'metrics.admission.json').is_file())
                return {}
            def close(self):events.append('adapter-close')
            def requests(self):return ''
        def sampler(*args,**kwargs):
            value=real_sampler(*args,**kwargs);created.append(value);return value
        pins={'qemu-system-aarch64':arm.QEMU,'libslirp.so.0':arm.SLIRP,'CODE.fd':arm.CODE,'VARS.fd':arm.VARS,'vgabios-ramfb.bin':arm.ROM}
        original_sha=arm.sha;self_test=self
        try:
            with patch.object(arm,'ignored',side_effect=lambda p:Path(p)),patch.object(arm,'sha',side_effect=lambda p:pins.get(Path(p).name) or original_sha(p)),patch.object(arm,'environment',return_value={}),patch.object(arm,'build_command',return_value=['fake-qemu']),patch.object(arm.subprocess,'check_output',return_value=''),patch.object(arm.subprocess,'Popen',side_effect=spawn),patch.object(arm,'load_flow',return_value=SimpleNamespace(Session=Adapter)),patch.object(metrics,'Sampler',side_effect=sampler):
                yield lambda:arm.Session(runtime,run,directory,http,cpus=1,stop=arm.strict_stop.StopState(strict)),events,created,run
        finally:
            ARCHIVE.mkdir(parents=True,exist_ok=True);saved=Path(tempfile.mkdtemp(prefix='session-',dir=ARCHIVE))
            shutil.copytree(directory,saved/'files');shutil.rmtree(directory)
    def test_actual_constructor_loads_correct_metrics_before_cont_default_and_strict(self):
        for strict in [False,True]:
            with self.subTest(strict=strict),self.construct(strict=strict) as (create,events,created,run):
                session=create()
                self.assertEqual(events,['query-kvm','query-status','query-cpus-fast','query-mice','query-pci','cont'])
                self.assertEqual(session.vcpu_threads,(threading.get_native_id(),));self.assertIsNone(session.cpu_sampler.worker)
                self.assertIs(session.cpu_sampler,created[0])
                session.close();self.assertEqual(events.count('query-cpus-fast'),1)
    def test_malformed_cpu_reply_never_continues_and_preserves_owned_cleanup(self):
        replies=[[],[{'cpu-index':True,'thread-id':202}],[{'cpu-index':0,'thread-id':True}],
                 [{'cpu-index':0,'thread-id':'202'}],[{'cpu-index':0,'thread-id':0}],
                 [{'cpu-index':0,'thread-id':202},{'cpu-index':0,'thread-id':203}]]
        for cpus in replies:
            with self.subTest(cpus=cpus),self.construct(cpus) as (create,events,created,run):
                with self.assertRaises(ValueError):create()
                self.assertNotIn('cont',events);self.assertEqual(events.count('quit'),1);self.assertEqual(events.count('reap'),1)
                self.assertEqual(json.loads((run/'qmp-preflight.json').read_text())['cpus'],cpus)
    def test_foreign_task_sampler_admission_failure_never_continues(self):
        with self.construct([{'cpu-index':0,'thread-id':0x7fffffff}]) as (create,events,created,run):
            with self.assertRaises(FileNotFoundError):create()
            self.assertNotIn('cont',events);self.assertEqual(events.count('quit'),1)
            self.assertIn('error',json.loads((run/'metrics.admission.json').read_text()))
    def test_sampler_error_stops_actual_session_input_but_allows_quit(self):
        with self.construct() as (create,events,created,run):
            session=create()
            with patch.object(session.cpu_sampler,'_sample',side_effect=ValueError('identity changed')):
                session.cpu_sampler.__enter__();session.cpu_sampler.worker.join(timeout=1)
                self.assertFalse(session.cpu_sampler.worker.is_alive())
            self.assertIn('identity changed',session.cpu_sampler.error)
            with self.assertRaises(RuntimeError):session.call('input-send-event',{'events':[]})
            self.assertTrue(session.stop.stopped)
            with self.assertRaises(arm.strict_stop.Stopped):session.call('input-send-event',{'events':[]})
            self.assertNotIn('input-send-event',events)
            with self.assertRaises(RuntimeError):session.cpu_sampler.__exit__(None,None,None)
            session.close();self.assertEqual(events.count('quit'),1);self.assertEqual(events.count('reap'),1)


if __name__=='__main__':unittest.main()
