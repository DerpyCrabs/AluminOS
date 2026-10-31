"""Pure authentication controls; never starts a VM, server or compiler."""
import importlib.util,os,tempfile,unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
spec=importlib.util.spec_from_file_location('native_host_inputs',Path(__file__).parents[1]/'native_host_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs)
class Authentication(unittest.TestCase):
    def setUp(self):
        (inputs.ROOT/'target').mkdir(exist_ok=True);self.temp=tempfile.TemporaryDirectory(dir=inputs.ROOT/'target',prefix='native-host-inputs-');self.addCleanup(self.temp.cleanup);self.root=Path(self.temp.name)
    def test_inventory_hashes_owned_regular_files_and_rejects_symlinks_and_special_files(self):
        tree=self.root/'fat';tree.mkdir();(tree/'kernel').write_bytes(b'actual owned bytes');self.assertEqual(inputs.inventory(tree),{'kernel':inputs.sha(tree/'kernel')});(tree/'link').symlink_to(tree/'kernel')
        with self.assertRaisesRegex(ValueError,'symlink'):inputs.inventory(tree)
        (tree/'link').unlink();os.mkfifo(tree/'special')
        with self.assertRaisesRegex(ValueError,'regular'):inputs.inventory(tree)
    def test_explicit_hash_and_owned_canonical_paths_precede_any_output(self):
        invocation=inputs.ROOT/'target/xtask/logs/not-a-fixture';out=self.root/'output'
        with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='aarch64')),self.assertRaisesRegex(ValueError,'SHA256'):inputs.prepare(invocation,invocation,out,'not-a-pin')
        self.assertFalse(out.exists())
        with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='aarch64')),self.assertRaisesRegex(ValueError,'canonical'):inputs.prepare(invocation,invocation,self.root/'..'/'escape','0'*64)
        self.assertFalse(out.exists())
    def test_wrong_host_rejects_before_input_or_output_effects(self):
        invocation=inputs.ROOT/'target/xtask/logs/not-a-fixture';out=self.root/'output'
        with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='x86_64')),self.assertRaisesRegex(ValueError,'assigned ARM'):
            inputs.prepare(invocation,invocation,out,'0'*64)
        self.assertFalse(out.exists())
    def test_changed_regular_file_and_link_are_rejected(self):
        path=self.root/'input';path.write_bytes(b'old');pin=inputs.sha(path);inputs.verify(path,pin);path.write_bytes(b'new')
        with self.assertRaisesRegex(ValueError,'changed'):inputs.verify(path,pin)
        link=self.root/'link';link.symlink_to(path)
        with self.assertRaisesRegex(ValueError,'regular'):inputs.verify(link,inputs.sha(path))
    def test_exclusive_persistent_claim_survives_aborted_run_without_prepared_mutation(self):
        document=self.root/'prepared.json';document.write_text('{"guest_started":false}');before=document.read_bytes();inputs.claim_run(self.root,'1'*64)
        self.assertTrue((self.root/'run.claim').is_file());self.assertEqual(document.read_bytes(),before)
        with self.assertRaises(FileExistsError):inputs.claim_run(self.root,'1'*64)
        self.assertEqual(document.read_bytes(),before)
    def test_two_concurrent_claimants_admit_exactly_one(self):
        import concurrent.futures,threading
        barrier=threading.Barrier(2)
        def claim():
            barrier.wait()
            try:inputs.claim_run(self.root,'2'*64);return True
            except FileExistsError:return False
        with concurrent.futures.ThreadPoolExecutor(max_workers=2)as pool:self.assertEqual(sorted(pool.map(lambda _:claim(),range(2))),[False,True])
    def test_executed_helper_snapshots_preserve_paths_hashes_and_old_bytes(self):
        a=self.root/'a/helper.py';b=self.root/'b/helper.py'
        for path in (a,b):path.parent.mkdir();path.write_bytes(b'actual executed bytes')
        out=self.root/'capture';out.mkdir();records=inputs.freeze_helpers(out,[a,b]);self.assertEqual(len(records),2)
        for path in (a,b):
            relative=path.relative_to(inputs.ROOT);copy=out/'executed-helpers'/relative;self.assertEqual(inputs.sha(copy),records[relative.as_posix()]);path.write_bytes(b'changed live bytes');self.assertEqual(copy.read_bytes(),b'actual executed bytes')
if __name__=='__main__':unittest.main()
