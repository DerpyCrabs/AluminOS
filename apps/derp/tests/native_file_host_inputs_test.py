"""HOST-only helper admission contracts; no capsule, image or guest effects."""
import copy,hashlib,importlib.util,json,os,subprocess,sys,tempfile,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3];spec=importlib.util.spec_from_file_location('files_host_admission',ROOT/'apps/derp/native_host_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs)
class ClosedHost(unittest.TestCase):
 def setUp(self):
  self.files={name:hashlib.sha256((ROOT/name).read_bytes()).hexdigest()for name in inputs.HOST_FILES};self.source={'version':1,'revision':'1'*40,'files':self.files};self.guest=dict(self.files)
  self.record={'version':1,'profile':inputs.HOST_PROFILE,'guest':{'kernel_sha256':inputs.GUEST_KERNEL,'source_manifest_sha256':inputs.GUEST_SOURCE,'candidate_selector':'contextinitialized-reserve01@'+inputs.CANDIDATES['contextinitialized-reserve01'],'frontend_manifest_sha256':inputs.FILES_FRONTEND,'library_manifest_sha256':inputs.FILES_LIBRARY},'ui':{'assets':'owned/assets','manifest':'owned/ui.json','manifest_sha256':inputs.geometry.UI_MANIFEST},'host':{'revision':'1'*40,'source_root':'owned/source','source_manifest':'owned/source.json','source_manifest_sha256':'2'*64}}
 def test_explicit_closed_host_files_and_old_guest_unchanged_helpers(self):
  self.assertEqual(inputs.host_contract(self.record,self.source,self.guest),self.files);self.assertEqual(len(inputs.HOST_LOADED),13);self.assertEqual(len(inputs.HOST_FILES),14);self.assertEqual(len(inputs.HOST_FILES-inputs.HOST_CHANGED),9)
  for name in inputs.HOST_FILES-inputs.HOST_CHANGED:
   changed=copy.deepcopy(self.source);changed['files'][name]='0'*64
   with self.subTest(name=name),self.assertRaisesRegex(ValueError,'unchanged helper'):inputs.host_contract(self.record,changed,self.guest)
 def test_both_compiled_identities_are_exact_and_cannot_be_crossed(self):
  for kernel,(source,candidate) in inputs.GUEST_IDENTITIES.items():
   record=copy.deepcopy(self.record);record['guest'].update(kernel_sha256=kernel,source_manifest_sha256=source,candidate_selector=candidate+'@'+inputs.CANDIDATES[candidate])
   self.assertEqual(inputs.host_contract(record,self.source,self.guest),self.files)
   for field in ('source_manifest_sha256','candidate_selector'):
    other=next(item for item in inputs.GUEST_IDENTITIES if item!=kernel)
    other_source,other_candidate=inputs.GUEST_IDENTITIES[other]
    changed=copy.deepcopy(record);changed['guest'][field]=other_source if field=='source_manifest_sha256' else other_candidate+'@'+inputs.CANDIDATES[other_candidate]
    with self.subTest(kernel=kernel,field=field),self.assertRaises(ValueError):inputs.host_contract(changed,self.source,self.guest)
  self.assertEqual(inputs.candidate(None),['gcrootdiagnostic01',inputs.CANDIDATE])
 def test_unknown_missing_duplicate_or_unpinned_host_module_rejected(self):
  for mutation in ('extra','missing','hash','revision','version'):
   changed=copy.deepcopy(self.source)
   if mutation=='extra':changed['files']['kernel/src/main.rs']='0'*64
   elif mutation=='missing':del changed['files']['apps/derp/native_file_geometry.py']
   elif mutation=='hash':changed['files']['apps/derp/native_host.py']='not-pinned'
   elif mutation=='revision':changed['revision']='3'*40
   else:changed['version']=True
   with self.subTest(mutation=mutation),self.assertRaises(ValueError):inputs.host_contract(self.record,changed,self.guest)
  with self.assertRaises(ValueError):json.loads('{"host":{},"host":{}}',object_pairs_hook=inputs.bundle.closed_object)
 def test_guest_candidate_data_and_ui_profile_cannot_be_replaced(self):
  for key in self.record['guest']:
   changed=copy.deepcopy(self.record);changed['guest'][key]='0'*64
   with self.subTest(key=key),self.assertRaises(ValueError):inputs.host_contract(changed,self.source,self.guest)
  for key,value in [('profile','unknown'),('version',True)]:
   changed=copy.deepcopy(self.record);changed[key]=value
   with self.assertRaises(ValueError):inputs.host_contract(changed,self.source,self.guest)
  changed=copy.deepcopy(self.record);changed['ui']['manifest_sha256']='0'*64
  with self.assertRaises(ValueError):inputs.host_contract(changed,self.source,self.guest)
 def test_exact_regular_owned_source_tree_rejects_changed_extra_link_and_fifo(self):
  (ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='host-source-test-')as temporary:
   root=Path(temporary);path=root/'helper.py';path.write_bytes(b'approved module');files={'helper.py':inputs.sha(path)};inputs.verify_host_tree(root,files);path.write_bytes(b'changed module')
   with self.assertRaises(ValueError):inputs.verify_host_tree(root,files)
   path.write_bytes(b'approved module');extra=root/'extra';extra.write_bytes(b'extra')
   with self.assertRaises(ValueError):inputs.verify_host_tree(root,files)
   extra.unlink();extra.symlink_to(path)
   with self.assertRaises(ValueError):inputs.verify_host_tree(root,files)
   extra.unlink();os.mkfifo(extra)
   with self.assertRaises(ValueError):inputs.verify_host_tree(root,files)
 def test_wrong_kernel_or_missing_review_pin_rejects_before_read_effects(self):
  missing=ROOT/'target/missing-host-input';self.assertFalse(missing.exists())
  for kernel,pin in [('0'*64,'1'*64),(inputs.GUEST_KERNEL,None),(inputs.GUEST_KERNEL,'bad')]:
   with self.assertRaisesRegex(ValueError,'explicit reviewed HOST'):inputs.admit_host(missing,pin,missing,kernel)
  self.assertFalse(missing.exists())
 def test_basic_rejects_host_overlay_before_missing_source_or_output_effects(self):
  from unittest.mock import patch
  from types import SimpleNamespace
  (ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='basic-host-reject-')as temporary:
   invocation=ROOT/'target/xtask/logs/no-host-fixture';out=Path(temporary)/'output'
   with patch.object(inputs.os,'uname',return_value=SimpleNamespace(machine='aarch64')),self.assertRaisesRegex(ValueError,'files-only'):
    inputs.prepare(invocation,invocation,out,'0'*64,host_manifest=Path(temporary)/'missing',host_sha='0'*64)
   self.assertFalse(out.exists())
 def test_run_prepared_cannot_override_host_revision(self):
  result=subprocess.run([sys.executable,'-B',str(ROOT/'apps/derp/native_host.py'),str(ROOT/'target/not-a-capsule'),'--run-prepared','--prepared-sha256','0'*64,'--host-manifest',str(ROOT/'target/not-a-manifest'),'--host-sha256','0'*64],capture_output=True,text=True,timeout=10)
  self.assertEqual(result.returncode,2);self.assertIn('run consumes only the reviewed prepared capsule',result.stderr)
if __name__=='__main__':unittest.main()
