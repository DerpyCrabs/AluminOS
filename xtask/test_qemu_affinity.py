import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import qemu_affinity as affinity


class Placement(unittest.TestCase):
    def setUp(self):
        parent=Path(__file__).resolve().parents[1]/'target/qemu-affinity-tests'
        parent.mkdir(parents=True,exist_ok=True)
        self.root=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        proc=self.root/'proc/100';proc.mkdir(parents=True)
        (proc/'status').write_text('PPid:\t200\n')
        (proc/'stat').write_text('100 (qemu) '+'0 '*19+'1234')
        (proc/'cmdline').write_bytes(b'qemu\0-S\0')
        exe=self.root/'qemu-system-x86_64';exe.write_bytes(b'test executable')
        (proc/'exe').symlink_to(exe)
        for tid in [100,101,102]:(proc/'task'/str(tid)).mkdir(parents=True)
        for cpu in range(3):
            d=self.root/f'sys/devices/system/cpu/cpu{cpu}/topology';d.mkdir(parents=True)
            (d/'thread_siblings_list').write_text(str(cpu));(d/'core_id').write_text(str(cpu))
        self.masks={t:[0,1,2] for t in [100,101,102]};self.calls=[]
        self.request=dict(parent_pid=200,executable='qemu-system-x86_64',cpus=[0],io=1,
                          qmp={'return':[{'cpu-index':0,'thread-id':101}]})
    def path(self,value):
        text=str(value)
        return self.root/text.lstrip('/') if text.startswith(('/proc','/sys')) else Path(value)
    def set_mask(self,tid,mask):
        self.calls.append((tid,list(mask)));self.masks[tid]=list(mask)
    def apply(self,request=None,setter=None,record=None,original=None):
        with patch.object(affinity,'Path',side_effect=self.path),patch.object(affinity.os,'sched_getaffinity',side_effect=lambda t:self.masks[t]),patch.object(affinity.os,'sched_setaffinity',side_effect=setter or self.set_mask):
            affinity.apply(100,request or self.request,record or self.root/'result.json',original_record=original)
    def test_owned_x86_threads_are_pinned_and_recorded(self):
        self.apply()
        self.assertEqual(self.masks,{100:[1],101:[0],102:[1]})
        record=json.loads((self.root/'result.json').read_text())
        self.assertEqual(record['status'],'applied');self.assertEqual(record['phase'],'before-cont')
        self.assertEqual(record['before']['101'],[0,1,2]);self.assertIn('0',record['topology'])
    def test_final_check_rejects_changed_thread_mask(self):
        self.apply()
        with patch.object(affinity,'Path',side_effect=self.path),patch.object(affinity.os,'sched_getaffinity',side_effect=lambda t:self.masks[t]):
            affinity.verify(100,self.root/'result.json')
            self.assertEqual(json.loads((self.root/'result.json').read_text())['final']['status'],'verified')
            self.masks[101]=[2]
            with self.assertRaises(ValueError):affinity.verify(100,self.root/'result.json')
        self.assertEqual(json.loads((self.root/'result.json').read_text())['final']['status'],'failed')

    def test_readmission_uses_only_original_owned_placement(self):
        self.apply();original=self.root/'result.json'
        (self.root/'proc/100/task/103').mkdir();self.masks[103]=[0]
        self.apply(record=self.root/'workload.json',original=original)
        self.assertEqual(self.masks[103],[1]);self.assertEqual(self.masks[101],[0])
        prior=json.loads(original.read_text());prior['starttime']='different';original.write_text(json.dumps(prior))
        before=len(self.calls)
        with self.assertRaises(ValueError):self.apply(record=self.root/'bad.json',original=original)
        self.assertEqual(len(self.calls),before)

    def test_aarch64_default_remains_supported(self):
        proc=self.root/'proc/100';(proc/'exe').unlink()
        exe=self.root/'qemu-system-aarch64';exe.write_bytes(b'test arm executable');(proc/'exe').symlink_to(exe)
        del self.request['executable'];self.apply();self.assertEqual(self.masks[101],[0])
    def test_invalid_identity_or_placement_never_changes_affinity(self):
        variants=[dict(parent_pid=201),dict(executable='other'),dict(cpus=[0],io=0),dict(cpus=[9]),
                  dict(qmp={'return':[{'cpu-index':0,'thread-id':999}]}),
                  dict(qmp={'return':[{'cpu-index':1,'thread-id':101}]})]
        for change in variants:
            request=copy.deepcopy(self.request);request.update(change)
            with self.assertRaises(ValueError):self.apply(request)
            self.assertEqual(self.calls,[])
        (self.root/'sys/devices/system/cpu/cpu1/topology/thread_siblings_list').write_text('0')
        with self.assertRaises(ValueError):self.apply()
        self.assertEqual(self.calls,[])
    def test_partial_failure_restores_every_original_thread_mask(self):
        def fail_once(tid,mask):
            if len(self.calls)==1:
                self.calls.append((tid,list(mask)));raise OSError('injected affinity failure')
            self.set_mask(tid,mask)
        with self.assertRaises(OSError):self.apply(setter=fail_once)
        self.assertEqual(self.masks,{100:[0,1,2],101:[0,1,2],102:[0,1,2]})
        self.assertEqual(json.loads((self.root/'result.json').read_text())['status'],'failed')



class Scheduler(Placement):
    def setUp(self):
        super().setUp()
        self.policies = {t: os.SCHED_IDLE for t in [100, 101, 102]}
        self.priorities = {t: 0 for t in [100, 101, 102]}
        self.nices = {t: 5 for t in [100, 101, 102]}
        self.io_priorities = {100: [2, 7], 101: [3, 0], 102: [3, 0]}
        self.scheduler_calls = []

    def scheduler_mocks(self):
        from contextlib import ExitStack
        stack = ExitStack()
        stack.enter_context(patch.object(affinity, 'Path', side_effect=self.path))
        stack.enter_context(patch.object(affinity.os, 'sched_getscheduler', side_effect=lambda t: self.policies[t]))
        stack.enter_context(patch.object(affinity.os, 'sched_getparam', side_effect=lambda t: affinity.os.sched_param(self.priorities[t])))
        stack.enter_context(patch.object(affinity.os, 'getpriority', side_effect=lambda which, t: self.nices[t]))
        def set_scheduler(tid, policy, param):
            self.scheduler_calls.append(('policy', tid))
            self.policies[tid] = policy
            self.priorities[tid] = param.sched_priority
        def set_nice(which, tid, nice):
            self.scheduler_calls.append(('nice', tid))
            self.nices[tid] = nice
        stack.enter_context(patch.object(affinity, '_io_priority', side_effect=lambda t: self.io_priorities[t]))
        stack.enter_context(patch.object(affinity, '_set_io_priority', side_effect=lambda t, p: self.io_priorities.__setitem__(t, p)))
        stack.enter_context(patch.object(affinity.os, 'sched_setscheduler', side_effect=set_scheduler))
        stack.enter_context(patch.object(affinity.os, 'setpriority', side_effect=set_nice))
        return stack

    def normalize(self, parent=200, exe=None, record=None):
        with self.scheduler_mocks():
            affinity.normalize_scheduler(100, parent, exe or self.root/'qemu-system-x86_64',
                                         record or self.root/'scheduler.json')

    def test_foreign_parent_or_executable_rejected_before_mutation(self):
        for parent, exe in [(201, self.root/'qemu-system-x86_64'),
                            (200, self.root/'other-qemu-system-x86_64')]:
            with self.assertRaises(ValueError): self.normalize(parent, exe)
            self.assertEqual(self.scheduler_calls, [])
            self.assertFalse((self.root/'scheduler.json').exists())

    def test_idle_main_and_helpers_become_normal(self):
        self.normalize()
        self.assertEqual(self.scheduler_calls[:2], [('policy', 100), ('nice', 100)])
        self.assertTrue(all(p == os.SCHED_OTHER for p in self.policies.values()))
        self.assertTrue(all(n == 5 for n in self.nices.values()))
        result = json.loads((self.root/'scheduler.json').read_text())
        self.assertEqual(result['status'], 'applied')
        self.assertEqual(result['before']['100']['policy'], os.SCHED_IDLE)
        with self.scheduler_mocks():
            affinity.verify_scheduler(100, self.root/'scheduler.json')
        self.assertEqual(json.loads((self.root/'scheduler.json').read_text())['final']['status'], 'verified')

    def test_io_policy_propagation_and_drift(self):
        self.normalize()
        self.assertEqual(self.io_priorities, {t: [2, 7] for t in (100, 101, 102)})
        self.io_priorities[101] = [3, 0]
        with self.scheduler_mocks(), self.assertRaises(ValueError):
            affinity.verify_scheduler(100, self.root/'scheduler.json')

    def test_idle_main_uses_ordinary_io_priority(self):
        self.io_priorities[100] = [3, 0]
        self.normalize()
        self.assertTrue(all(p == [2, 4] for p in self.io_priorities.values()))

    def test_io_priority_parser(self):
        for value, expected in [('idle', [3, 0]), ('best-effort: prio 7', [2, 7]),
                                ('none: prio 0', [0, 0]), ('realtime: prio 2', [1, 2])]:
            with patch.object(affinity.subprocess, 'check_output', return_value=value):
                self.assertEqual(affinity._io_priority(100), expected)
        with patch.object(affinity.subprocess, 'check_output', return_value='unexpected'):
            with self.assertRaises(ValueError): affinity._io_priority(100)

    def test_verification_detects_changed_policy_and_new_helper(self):
        self.normalize()
        self.policies[101] = os.SCHED_IDLE
        with self.scheduler_mocks(), self.assertRaises(ValueError):
            affinity.verify_scheduler(100, self.root/'scheduler.json')
        self.policies[101] = os.SCHED_OTHER
        (self.root/'proc/100/task/103').mkdir()
        self.policies[103] = os.SCHED_IDLE
        self.priorities[103] = 0
        self.nices[103] = 0
        self.io_priorities[103] = [3, 0]
        with self.scheduler_mocks(), self.assertRaises(ValueError):
            affinity.verify_scheduler(100, self.root/'scheduler.json')
        self.assertEqual(json.loads((self.root/'scheduler.json').read_text())['final']['status'], 'failed')

if __name__=='__main__':unittest.main()
