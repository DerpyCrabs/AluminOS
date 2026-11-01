"""Offline verifier controls; synthetic records never qualify a guest."""
import importlib.util,json,tempfile,unittest,copy
from pathlib import Path
spec=importlib.util.spec_from_file_location('native_files_qualify',Path(__file__).with_name('native_files_qualify.py'));q=importlib.util.module_from_spec(spec);spec.loader.exec_module(q)
admission=q.load('qualifier_identity_controls',Path(__file__).parents[1]/'native_host_inputs.py')
LEGACY='contextinitialized-reserve01@'+admission.CANDIDATES['contextinitialized-reserve01']
class Contracts(unittest.TestCase):
    def test_basic_missing_or_arbitrary_dynamic_views_cannot_qualify(self):
        prepared={'workflow':'files','candidate_selector':LEGACY,'candidate_sha256':LEGACY.split('@')[1],'frontend_manifest_sha256':q.FRONTEND,'library_manifest_sha256':q.LIBRARY,'library_files':6,'max_run_seconds':240}
        result={'workflow':'files','native_file_operations':{'complete':True,'all_roots_retired':True,'roots':[3,8,10,12,14,16]}}
        launches=''.join(f'derp-native launch view={view} status=0 producer=1 app={view-1} reopen=false\n'for view in [3,8,10,12,14,16])
        self.assertEqual(q.file_contract(prepared,result,launches,LEGACY),[3,8,10,12,14,16])
        for section,key,value in [('prepared','workflow','basic'),('result','workflow','basic'),('prepared','candidate_selector','gcrootdiagnostic01@'+'a'*64),('prepared','frontend_manifest_sha256','0'*64),('prepared','max_run_seconds',241)]:
            p,r=copy.deepcopy(prepared),copy.deepcopy(result);(p if section=='prepared'else r)[key]=value
            with self.assertRaises(ValueError):q.file_contract(p,r,launches,LEGACY)
        for roots in ([3],[3,8,8,12,14,16],[3,8,10,12,14,99],[True,8,10,12,14,16]):
            r=copy.deepcopy(result);r['native_file_operations']['roots']=roots
            with self.assertRaises(ValueError):q.file_contract(prepared,r,launches,LEGACY)
        with self.assertRaises(ValueError):q.file_contract(prepared,{},launches,LEGACY)
    def test_selected_identity_uses_actual_admission_pairs_descriptor_host_and_data(self):
        for kernel,(source,name)in admission.GUEST_IDENTITIES.items():
            digest=admission.CANDIDATES[name];selector=name+'@'+digest
            prepared={'kernel_sha256':kernel,'source_manifest_sha256':source,'candidate_selector':selector,'candidate_sha256':digest}
            guest={'kernel_sha256':kernel,'source_manifest_sha256':source,'candidate_selector':selector,'frontend_manifest_sha256':q.FRONTEND,'library_manifest_sha256':q.LIBRARY};host={'guest':guest};data={'candidate':selector}
            self.assertEqual(q.selected_identity(prepared,admission,host,data,digest),selector)
            for other_kernel,(other_source,other_name)in admission.GUEST_IDENTITIES.items():
                if other_kernel==kernel:continue
                for changed in ({'kernel_sha256':other_kernel},{'source_manifest_sha256':other_source},{'candidate_selector':other_name+'@'+admission.CANDIDATES[other_name]},{'candidate_sha256':admission.CANDIDATES[other_name]}):
                    with self.assertRaises(ValueError):q.selected_identity({**prepared,**changed},admission,host,data,digest)
            for badhost,baddata,baddescriptor in [({'guest':{**guest,'source_manifest_sha256':'0'*64}},data,digest),(host,{'candidate':'wrong'},digest),(host,data,'0'*64)]:
                with self.assertRaises(ValueError):q.selected_identity(prepared,admission,badhost,baddata,baddescriptor)
    def test_every_dynamic_view_has_one_expected_root_text_or_image_role(self):
        roots=[3,9,11,13,15,16];views=list(range(3,18));reviews=[3,3,3,3,6,6,7,8,10,12,14,15,17];q.view_contract(roots,views,reviews)
        for changed in (views[:-1],views+[99],views[:-1]+[99]):
            with self.assertRaises(ValueError):q.view_contract(roots,changed,reviews)
        for changed in (reviews[:-1],reviews[:7]+[9]+reviews[8:],reviews[:10]+[16,17]):
            with self.assertRaises(ValueError):q.view_contract(roots,views,changed)
    def test_required_actions_bind_exact_f2_punctuation_save_and_two_pastes(self):
        def chord(*codes):return [(c,True)for c in codes]+[(c,False)for c in reversed(codes)]
        rename=[('f2',True),('f2',False),*chord('ctrl','a'),*[(('dot'if c=='.'else c),down)for c in 'renamed.txt'for down in (True,False)]]
        groups=[('-rename',rename),('-rename-submit',[('ret',True),('ret',False)]),('-rename-save',chord('ctrl','s')),('-paste',chord('ctrl','v')),('-paste',chord('ctrl','v'))];keys=[];actions={}
        for index,(suffix,transitions)in enumerate(groups):
            start=index*100;actions[str(index)+suffix]=start
            for offset,(code,down)in enumerate(transitions):keys.append({'code':code,'down':down,'serial_after':start+offset})
        q.verify_action_keys(keys,actions)
        for changed in (keys[:-1],[{**row,'code':'minus'}if row['code']=='dot'else row for row in keys],list(reversed(keys))):
            with self.assertRaises(ValueError):q.verify_action_keys(changed,actions)
    def test_capture_metadata_binds_start_pixels_and_exact_native_completion(self):
        import hashlib
        frame=(2,2,b'RGB'*4);metadata={'capture':'fresh.ppm','started_ns':30,'finished_ns':40,'width':2,'height':2,'rgb_sha256':hashlib.sha256(frame[2]).hexdigest()}
        self.assertTrue(q.observed(metadata,frame,20))
        keys=[{'view':13,'serial_after':8,'completed_seen_ns':35}];self.assertEqual(q.completed_before(keys,13,10),35)
        with self.assertRaises(ValueError):q.observed(metadata,frame,q.completed_before(keys,13,10))
        for changed in ({'started_ns':20},{'started_ns':41},{'width':3},{'rgb_sha256':'0'*64},{'started_ns':30.0}):
            with self.assertRaises(ValueError):q.observed({**metadata,**changed},frame,20)
    def test_review_protocol_rejects_missing_reordered_or_forged_intents(self):
        reviews=copy.deepcopy(q.REVIEWS);q.review_contract(reviews)
        for changed in (reviews[:-1],list(reversed(reviews)),[{**row,'readable_text':'wrong'}if row.get('readable_text')else row for row in reviews]):
            with self.assertRaises(ValueError):q.review_contract(changed)
    def test_repeated_keys_bind_each_own_completion_slice_not_later_duplicate(self):
        receipt=q.load('qualifier_receipt_controls',Path(__file__).parents[1]/'native_host_oracle.py')
        def raw(token):return f'Shell input adopted view=13 token={token} key=65 label=97 down=1\nShell input completed view=13 token={token} status=0\n'
        serial=raw(1)+raw(2);keys=[{'view':13,'token':token,'code':'a','down':True,'serial_after':after,'sent_ns':token*2+10,'completed_seen_ns':token*2+11}for token,after in [(1,0),(2,len(raw(1)))]]
        q.verify_keys(keys,serial,receipt)
        for changed in (serial.replace('token=1 status=0','token=1 status=8'),serial.replace('token=2 key=65','token=3 key=65')):
            with self.assertRaises(ValueError):q.verify_keys(keys,changed,receipt)
    def test_evidence_path_rejects_parent_symlink_even_when_leaf_regular(self):
        root=Path(__file__).resolve().parents[3]/'target';root.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root,prefix='native-file-qualify-')as temporary:
            out=Path(temporary);(out/'real').mkdir();(out/'real/data').write_bytes(b'fixture');(out/'link').symlink_to(out/'real',target_is_directory=True)
            self.assertEqual(q.child(out,'real/data').read_bytes(),b'fixture')
            for path in ('../escape','/absolute','link/data'):
                with self.assertRaises(ValueError):q.child(out,path)
if __name__=='__main__':unittest.main()
