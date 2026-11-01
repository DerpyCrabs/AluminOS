#!/usr/bin/env python3
"""Execute pinned focus-chain/designation/key-target/parent source on ARM host.

Callback-free controlled composition only, with stack-backed GC/DOM doubles.
The modal save/restore contract is checked separately; no engine mutation/VM.
"""
import argparse,hashlib,json,os,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
PINS={'Element.cpp':'cb575099127e6dffae42c02bf6fbcfcaf0dc12afe22a71eb744d2d633e63e58f','Focus.cpp':'707b82e7d31681da49098037f87812045cbff35e54265cc49133518723a43a97','Node.cpp':'ea211e78f8208663e5a2e1e166e33af8aec22b8ded0a2accf70c163ca8cbf99e','Document.cpp':'9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f','EventHandler.cpp':'14f7c1e102beaf80e70f075a752d07ff02fc5b3474aba7a171fc4686626e49b9'}
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def between(s,a,b):
 start=s.index(a);return s[start:s.index(b,start)]
def assemble(src):
 focus=(src/'Focus.cpp').read_text();node=(src/'Node.cpp').read_text();doc=(src/'Document.cpp').read_text();key=(src/'EventHandler.cpp').read_text()
 parts={
 'NODE_REMOVED':'namespace DOM{'+between(node,'void Node::removed_from(Node*, Node&)','\n// https://dom.spec.whatwg.org/#concept-node-move-ext')+'}',
 'ELEMENT_FOCUSABLE':'namespace DOM{'+between((src/'Element.cpp').read_text(),'bool Element::is_focusable() const','\nvoid Element::set_had_duplicate_attribute_during_tokenization')+'}',
 'NODE_PARENT':'namespace DOM{'+between(node,'EventTarget* Node::get_parent(Event const&)','\nvoid Node::set_needs_layout_tree_update')+'}',
 'DOCUMENT_PARENT':'namespace DOM{'+between(doc,'EventTarget* Document::get_parent(Event const& event)','\n// https://html.spec.whatwg.org/multipage/document-lifecycle.html#completely-loaded')+'}',
 'FOCUS_CHAIN':between(focus,'static Vector<GC::Root<DOM::Node>> focus_chain','\n// https://html.spec.whatwg.org/multipage/interaction.html#focusing-steps'),
 'COMMON_CHAIN':between(focus,'    while (!old_chain.is_empty()','    // 2. For each entry entry in old chain'),
 'DESIGNATE':between(focus,'        if (entry->is_document())','        // 2. If entry is an element, let focus event target'),
 'FOCUSING':between(focus,'void run_focusing_steps(','\n// https://html.spec.whatwg.org/multipage/interaction.html#unfocusing-steps'),
 'KEY_DISPATCH':between(key,'EventResult EventHandler::fire_keyboard_event(','\n// https://w3c.github.io/uievents/#unicode-character-categories'),
 }
 fixture=ROOT/'apps/derp/tests/fixtures/reopen-focus.cpp';body=fixture.read_text()
 for name,text in parts.items():
  marker='/* '+name+' */';assert body.count(marker)==1;body=body.replace(marker,text)
 return body
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('output',type=Path);a=p.parse_args();out=a.output.absolute();src=a.source.resolve()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh owned ARM output required')
 for name,pin in PINS.items():
  if sha(src/name)!=pin:raise ValueError('native099 source required: '+name)
 compiler=ROOT/'artifacts/cxx/work/host/usr/lib/llvm-19/bin/clang++'
 if sha(compiler)!='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1':raise ValueError('pinned compiler required')
 body=assemble(src);fixture=ROOT/'apps/derp/tests/fixtures/reopen-focus.cpp'
 out.mkdir(parents=True);(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'fixture.cpp').write_bytes(fixture.read_bytes())
 for name in PINS:(out/name).write_bytes((src/name).read_bytes())
 rows=[]
 # This mutant pretends detached nodes still have a document parent. It must
 # fail the lost-Window-delivery case; the real parent algorithm returns null.
 for name,text,expected in [('actual',body,0),('invent-detached-parent',body.replace('return parent();','return parent() ? parent() : &document();'),13)]:
  cpp=out/(name+'.cpp');cpp.write_text(text);binary=out/name;argv=[str(compiler),'--target=aarch64-linux-gnu','-std=c++20','-fno-rtti','-nostdinc++','-nostdlib++',str(cpp),'-o',str(binary)];env={'PATH':'/usr/bin:/bin','LD_LIBRARY_PATH':str(ROOT/'artifacts/cxx/work/host/usr/lib/aarch64-linux-gnu')}
  run=subprocess.run(argv,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-compile.log')).write_bytes(run.stdout)
  if run.returncode:raise SystemExit('compile failed; retained')
  run=subprocess.run([str(binary)],env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-run.log')).write_bytes(run.stdout);rows.append({'case':name,'exit':run.returncode,'expected':expected,'argv':argv,'source_sha256':sha(cpp),'binary_sha256':sha(binary)})
  if run.returncode!=expected:raise SystemExit('unexpected source contract result; retained')
 (out/'result.json').write_text(json.dumps({'scope':__doc__,'inputs':PINS,'checker_sha256':sha(Path(__file__)),'fixture_sha256':sha(fixture),'cases':rows},indent=2)+'\n');print(json.dumps(rows))
if __name__=='__main__':main()
