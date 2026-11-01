"""Strict native-only file-operation observation controls; starts no guest."""
import importlib.util,unittest
from pathlib import Path
spec=importlib.util.spec_from_file_location('native_file_gate',Path(__file__).parents[1]/'native_file_gate.py');gate=importlib.util.module_from_spec(spec);spec.loader.exec_module(gate)
def response(cpp,key,method,path,gen=2):
    return f'derp-local admission cpp={cpp} generation={gen} method={method} path={path} key=Key {{ generation: ConnectionGeneration({gen}), id: {key} }}\nderp-local dispatch cpp={cpp} generation={gen} key={key} headers=200\nderp-local dispatch cpp={cpp} generation={gen} key={key} finish=0\n'
def transfer():
    return ('derp-native clipboard-read view=13 generation=18446744073709551615 count=1 cut=false\n'+response(21,8,'POST','/api/file-jobs')+response(22,9,'GET','/api/file-jobs/local-2-1')+'derp-native clipboard-complete view=13 generation=18446744073709551615 success=true accepted=true\n')
class NativeTransfer(unittest.TestCase):
    def test_actual_local_identity_and_clipboard_epoch_are_distinct(self):
        result=gate.transfer(transfer(),13,False);self.assertEqual(result['clipboard_generation'],2**64-1);self.assertEqual(result['connection_generation'],2);self.assertEqual(result['job'],'local-2-1');self.assertEqual(result['post_cpp'],21)
        self.assertIsNone(gate.transfer(transfer().split('derp-native clipboard-complete')[0],13,False))
    def test_wrong_receipt_generation_cpp_status_and_job_identity_cannot_qualify(self):
        original=transfer()
        for before,after in [('view=13 generation=18446744073709551615 success','view=14 generation=18446744073709551615 success'),('success=true','success=false'),('accepted=true','accepted=false'),('count=1','count=2'),('cut=false','cut=true'),('local-2-1','local-3-1'),('headers=200','headers=404'),('cpp=21 generation=2 key=8 finish=0','cpp=99 generation=2 key=8 finish=0'),('ConnectionGeneration(2)','ConnectionGeneration(3)'),('finish=0','finish=8')]:
            with self.subTest(after=after),self.assertRaises(ValueError):gate.transfer(original.replace(before,after,1),13,False)
    def test_stale_missing_duplicate_and_out_of_order_events_are_rejected(self):
        original=transfer()
        for value in [original+response(23,10,'POST','/api/file-jobs'),original+response(23,10,'GET','/api/file-jobs/local-2-2'),original+original,original.replace('derp-native clipboard-complete','derp-native clipboard-set view=13 count=1 cut=true accepted=true\nderp-native clipboard-complete'),original.replace('derp-local dispatch cpp=22 generation=2 key=9 finish=0\n',''),original.replace('local-2-1','native-2-1')]:
            with self.assertRaises(ValueError):gate.transfer(value,13,False)
        complete=original.splitlines()[-1]+'\n'
        with self.assertRaises(ValueError):gate.transfer(complete+original[:-len(complete)],13,False)
        self.assertIsNone(gate.transfer(original,13,False,after=len(original)))
    def test_global_ids_and_canonical_u64_values_are_not_reused_or_fabricated(self):
        original=transfer();complete=original.splitlines()[-1]+'\n'
        for cpp,key in [(21,10),(23,9)]:
            value=original.replace(complete,response(cpp,key,'GET','/api/file-jobs/local-2-1')+complete)
            with self.assertRaises(ValueError):gate.transfer(value,13,False)
        for epoch in ('0','01',str(2**64)):
            with self.assertRaises(ValueError):gate.transfer(original.replace(str(2**64-1),epoch),13,False)
    def test_reopen_requires_full_retirement_same_app_and_new_view_after_action(self):
        old='derp-native launch view=5 status=0 producer=1 app=4 reopen=true\n'
        retirement='Shell retirement cancel view=5\nShell retirement collected view=5\nShell retirement barrier view=5\nderp-native closed view=5 result=Ok(())\n';anchor=len(old+retirement)
        new='derp-native launch view=9 status=0 producer=1 app=4 reopen=true\n'
        self.assertEqual(gate.reopened(old+retirement+new,5,anchor),9)
        for value in [old+new,old+retirement+new.replace('app=4','app=8'),old+retirement+new.replace('view=9','view=5'),old+retirement+new.replace('reopen=true','reopen=false')]:self.assertIsNone(gate.reopened(value,5,anchor))
        self.assertIsNone(gate.reopened(old+retirement+new,5,len(old+retirement+new)))
        with self.assertRaises(ValueError):gate.reopened(old+retirement+new+new.replace('view=9','view=10'),5,anchor)
if __name__=='__main__':unittest.main()
