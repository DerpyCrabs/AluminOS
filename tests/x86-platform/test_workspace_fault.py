import importlib.util
from pathlib import Path
import unittest
spec=importlib.util.spec_from_file_location('fault',Path(__file__).with_name('workspace_fault.py'))
fault=importlib.util.module_from_spec(spec);spec.loader.exec_module(fault)

class SavedStack(unittest.TestCase):
    def test_only_bounded_read_commands_from_complete_registers(self):
        calls=[]
        def call(name,args):calls.append((name,args));return 'raw memory'
        value=fault.capture(call,{'0':'RSP=0000040000ff10d0 RBP=0000040000ff1170'})
        self.assertEqual(len(calls),2)
        self.assertEqual(calls[0],('human-monitor-command',{'command-line':'x /32gx 0x0000040000ff10d0','cpu-index':0}))
        self.assertEqual(value['RSP']['raw'],'raw memory')
        for raw in ('RSP=0','RSP=0000040000ff10d1','RSP=1234040000ff10d0','RSP=0000840000ff10d0','RSP=0000000000000000','RSP=0000040000ff10d0 RSP=0000040000ff1170'):
            calls.clear();fault.capture(call,{'0':raw});self.assertEqual(calls,[])

    def test_unreadable_stack_does_not_hide_original_timeout(self):
        def call(*args):raise RuntimeError('unmapped')
        value=fault.capture(call,{'0':'RSP=0000040000ff10d0 RBP=0000040000ff1170'})
        self.assertIn('unmapped',value['RSP']['error'])

    def test_explicit_preflight_stops_reads_resumes_and_rejects_partial_data(self):
        for partial in (None, 'RSP', 'RBP'):
            calls=[]
            def call(name,args=None):
                calls.append((name,args))
                if name=='query-status':return {'running':False}
                if name=='human-monitor-command':
                    if args['command-line']=='info registers':return 'RSP=0000040000ff10d0 RBP=0000040000ff1170'
                    address=int(args['command-line'].split()[-1],16)
                    if partial == ('RSP' if address == 0x40000ff10d0 else 'RBP'):return 'Cannot access memory'
                    return ''.join(f'{address+i*16:016x}: 0x0000000000000000 0x0000000000000000\r\n' for i in range(16))
            if partial == 'RSP':
                with self.assertRaisesRegex(ValueError,'complete bounded'):fault.preflight(call)
            else:
                result=fault.preflight(call);self.assertTrue(result['stacks']['RSP']['complete'])
                if partial == 'RBP':self.assertFalse(result['stacks']['RBP']['complete'], 'optimized RBP is not a required frame pointer')
            self.assertEqual(calls[0],('stop',None));self.assertEqual(calls[-1],('cont',None))
            self.assertEqual(len(calls),6)
            self.assertTrue(all(name in ('stop','query-status','human-monitor-command','cont') for name,args in calls))

if __name__=='__main__':unittest.main()
