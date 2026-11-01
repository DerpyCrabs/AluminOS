"""Read-only authentication of copied corrected03 evidence and regression source bodies."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path

HERE=Path(__file__).resolve().parent
GUEST='11601dfa05e7a19713e84498fe227effb4cef7dde471bf552dcd13010dd14516'
NATIVE='099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d'
SERIAL='7654e6bd8905e70104ea7767c2704a53a5310258b4032787589a52de43978f21'
QMP='9f01f1abdacfe89dce95e91402f80e09640ed17a55aadb8b0f96225704c41b42'

def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def function(text,anchor):
    if text.count(anchor)!=1:raise ValueError('unique source method required: '+anchor)
    start=text.index(anchor);brace=text.index('{',start);depth=1;end=brace+1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]+'\n'

def authenticate(evidence):
    evidence=Path(evidence);frozen=evidence/'frozen116';native=evidence/'native099'
    assert sha(frozen/'source-manifest.json')==GUEST
    files=json.loads((frozen/'source-manifest.json').read_text())['files']
    snapshot_path=frozen/'source/xtask/snapshot.py';assert sha(snapshot_path)==files['xtask/snapshot.py']
    spec=importlib.util.spec_from_file_location('frozen_snapshot_verifier',snapshot_path);snapshot=importlib.util.module_from_spec(spec);spec.loader.exec_module(snapshot)
    snapshot.verify(frozen/'source',frozen/'source-manifest.json')
    assert sha(native/'descriptor.json')==NATIVE
    descriptor=json.loads((native/'descriptor.json').read_text());pins=json.loads((HERE/'fixtures/source-pins.json').read_text())
    declared={r['name']:r['sha256']for r in descriptor['evidence']}
    for name in ('preparation-manifest.json','presentation-derivative.json','context-initialization.json'):
        assert sha(native/name)==declared[name],name
    prep=json.loads((native/'preparation-manifest.json').read_text())['files']
    source_bodies={}
    for name,row in pins.items():
        if name=='fixture_sha256':continue
        source=native/'source/Libraries'/name
        assert sha(source)==row['full_source_sha256']==prep['work/native-source/ladybird/Libraries/'+name],name
        source_bodies[name]=[function(source.read_text(),anchor)for anchor in row['functions']]
    # Document's three style replacements do not touch any tested teardown body.
    path=frozen/'source/toolchains/cxx/shadow-invalidation/prepare.py';spec=importlib.util.spec_from_file_location('authenticated_shadow',path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
    compiled=next(r for r in json.loads((native/'presentation-derivative.json').read_text())['compiled']if r['member']=='Document.cpp.o')
    assert sha(path)==compiled['recipe_sha256']
    original=(native/'source/Libraries/LibWeb/DOM/Document.cpp').read_text();transformed=module.transform(original)
    assert hashlib.sha256(transformed.encode()).hexdigest()==compiled['source_sha256']
    for anchor,body in zip(pins['LibWeb/DOM/Document.cpp']['functions'],source_bodies['LibWeb/DOM/Document.cpp']):assert function(transformed,anchor)==body
    assert sha(HERE/'fixtures/upstream.inc')==pins['fixture_sha256']
    for name,bodies in source_bodies.items():
        for body in bodies:
            if body.startswith('void increment_destroyed()'):body=body.replace('void increment_destroyed()','void DocumentDestructionState::increment_destroyed()',1)
            assert body in (HERE/'fixtures/upstream.inc').read_text(),name
    assert function((frozen/'source/personality/browser-shell/ShellView.cpp').read_text(),'void ShellView::close()')==(HERE/'fixtures/original-close.inc').read_text()
    inventory=json.loads((native/'inputs-manifest.json').read_text());expected={r['name']:r['sha256']for r in descriptor['archives']+[descriptor['bridge'],descriptor['resources']]}
    assert len(expected)==78 and expected=={r['name']:r['sha256']for r in inventory}
    raw=evidence/'corrected03/reserve/vm';assert sha(raw/'serial.log')==SERIAL and sha(raw/'qmp.jsonl')==QMP
    assert sha(raw/'flow/close-113.ppm')=='94571ca8cced8d0799329773e7699f7f6d48cc75a8945b270373dc90bbf19b24'
    serial=(raw/'serial.log').read_text();begin=serial.index('Shell retirement cancel view=15 requests=4 controllers=10');tail=serial[begin:]
    assert all(f'browser-response id={request} finish=6'in tail for request in(437,442,443,445))
    assert 'browser-response id=446 finish=0'in tail and 'AluminOS-retention gc completed='in tail
    assert not any(marker in tail for marker in('Shell retirement collected view=15','Shell retirement barrier view=15','derp-native closed view=15','shell-closed view=15 proof=1','TEST FAIL','AluminOS: FATAL'))
    return dict(guest=GUEST,guest_files=len(files),native=NATIVE,native_inventory_leaves=len(expected),native_leaf_scope='Inventory matches pinned descriptor; actual frozen leaf hashes independently checked read-only on Spark1 before copy',serial=SERIAL,qmp=QMP,upstream_source_methods=sum(len(row['functions'])for key,row in pins.items()if key!='fixture_sha256'),document_teardown_bodies_equal_after_native_style_derivative=True,native_completion_observed=[437,442,443,445],later_request_completed=446,collection_record_after_close=True,retirement_collected_barrier_closed_observed=False,scope='Authenticates source and raw phase evidence; does not identify actual retained Google root')

if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('evidence',type=Path);args=parser.parse_args();print(json.dumps(authenticate(args.evidence),indent=2))
