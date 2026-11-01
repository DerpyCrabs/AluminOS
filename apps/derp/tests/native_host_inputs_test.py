"""Pure authentication controls; never starts a VM, server or compiler."""
import importlib.util,os,tempfile,unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
spec=importlib.util.spec_from_file_location('native_host_inputs',Path(__file__).parents[1]/'native_host_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs)
class Authentication(unittest.TestCase):
    def setUp(self):
        (inputs.ROOT/'target').mkdir(exist_ok=True);self.temp=tempfile.TemporaryDirectory(dir=inputs.ROOT/'target',prefix='native-host-inputs-');self.addCleanup(self.temp.cleanup);self.root=Path(self.temp.name)
    def test_explicit_candidate_selection_is_closed_and_legacy_default_is_preserved(self):
        old='gcrootdiagnostic01@c7526e62d5e19de1920c9a044a937ad596624409afa88214089acf5bbfae4674'
        eager='contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411'
        reserve='contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d'
        self.assertEqual(inputs.candidate(None),old.split('@'))
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':reserve}):self.assertEqual(inputs.candidate(None),old.split('@'))
        for selector in (old,eager,reserve):self.assertEqual(inputs.candidate(selector),selector.split('@'))
        for selector in ('',reserve+' ',reserve.replace('099c','099C'),reserve.replace('contextinitialized-reserve01','unknown'),reserve.split('@')[1],reserve.replace('099c','199c'),reserve+'@extra'):
            with self.assertRaisesRegex(ValueError,'candidate'):inputs.candidate(selector)
    def test_rejected_candidate_precedes_missing_input_and_does_not_create_output(self):
        invocation=inputs.ROOT/'target/xtask/logs/not-a-fixture';out=self.root/'output'
        with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='aarch64')),self.assertRaisesRegex(ValueError,'candidate'):
            inputs.prepare(invocation,invocation,out,'0'*64,candidate_selector='unknown@'+'0'*64)
        self.assertFalse(out.exists())
    def test_selected_initialized_candidate_still_requires_exact_actual_descriptor(self):
        logs=inputs.ROOT/'target/xtask/logs';logs.mkdir(parents=True,exist_ok=True);temp=tempfile.TemporaryDirectory(dir=logs,prefix='native-host-candidate-');self.addCleanup(temp.cleanup);invocation=Path(temp.name)
        import json,hashlib
        names=('kernel/src/derp_native.rs','kernel/src/browser_services.rs','xtask/https_fixture.py','board/qemu-virt/browser-gpu-launch-contract.txt');manifest={}
        for name in names:
            path=invocation/'source'/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(b'actual source fixture');manifest[name]=hashlib.sha256(path.read_bytes()).hexdigest()
        (invocation/'source-manifest.json').write_text(json.dumps({'files':manifest}));descriptor=invocation/'browser-inputs/candidate-evidence/descriptor.json';descriptor.parent.mkdir(parents=True);descriptor.write_bytes(b'wrong actual descriptor')
        with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='aarch64')),self.assertRaisesRegex(ValueError,'authenticated input changed'):
            inputs.prepare(invocation,invocation,self.root/'output','0'*64,candidate_selector='contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d')
        self.assertFalse((self.root/'output').exists())
    def test_run_prepared_cannot_override_its_authenticated_candidate(self):
        import subprocess,sys
        output=self.root/'unprepared';command=[sys.executable,'-B',str(Path(__file__).parents[1]/'native_host.py'),str(output),'--run-prepared','--prepared-sha256','0'*64,'--candidate','contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d']
        result=subprocess.run(command,capture_output=True,text=True,timeout=10)
        self.assertEqual(result.returncode,2);self.assertIn('run consumes only the reviewed prepared capsule',result.stderr);self.assertFalse(output.exists())
    def test_file_workflow_requires_explicit_initialized_candidate_and_closed_data(self):
        old=inputs.candidate(None);initialized=inputs.candidate('contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d')
        self.assertEqual(inputs.workflow_inputs('basic',old,None,None),{'workflow':'basic'})
        for mode,selected,path,pin in [('files',old,self.root/'missing','0'*64),('files',initialized,None,None),('files',initialized,self.root/'missing','bad'),('other',initialized,None,None),('basic',old,self.root/'missing','0'*64)]:
            with self.assertRaises(ValueError):inputs.workflow_inputs(mode,selected,path,pin)
    def test_bundle_helper_pin_is_checked_before_sealed_workflow_or_output(self):
        path=self.root/'bundle.py';path.write_text('original bundle');pin=inputs.sha(path);path.write_text('changed bundle')
        with patch.object(inputs.bundle,'__file__',str(path)),self.assertRaisesRegex(ValueError,'authenticated input changed'):inputs.prepared_workflow(self.root,{'workflow':'basic','bundle_sha256':pin})
        with self.assertRaisesRegex(ValueError,'helper pin'):inputs.prepared_workflow(self.root,{'workflow':'files'})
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
