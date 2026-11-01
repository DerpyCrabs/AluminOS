#!/usr/bin/env python3
"""Execute the original pinned Node::remove and removed_from focus/layout defect.

Uses the callback-free controlled focus/key fixture, not a live DOM/guest claim.
Non-focus removal services are inert; the complete removal body is retained.
"""
import argparse,hashlib,importlib.util,json,os,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('focus_source',HERE/'reopen_focus_contract.py');focus=importlib.util.module_from_spec(spec);spec.loader.exec_module(focus)
ROOT=focus.ROOT
PINS={**focus.PINS,"HTMLDialogElement.cpp":"79f9716fdf923aee210ec6d7dcbab8473ab2669371f1672690ba07a596b4d8ce","ShadowRoot.cpp":"6b70624932ed1cc126abc36d0f1e67053cee5c4bd6accbb24701b6a9ba3ade53","HTMLInputElement.cpp":"62b6d387516925ce8963070a75dda6670feaf0de0d1c6c150d47e322aa844800"}
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('output',type=Path);p.add_argument('--shadow',type=Path);p.add_argument('--modal-shadow',type=Path);a=p.parse_args();src=a.source.resolve();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh owned ARM output required')
 for name,pin in PINS.items():
  if focus.sha(src/name)!=pin:raise ValueError('native099 source required')
 compiler=ROOT/'artifacts/cxx/work/host/usr/lib/llvm-19/bin/clang++'
 if focus.sha(compiler)!='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1':raise ValueError('pinned compiler required')
 changed=None
 if a.shadow:
  recipe_path=ROOT/'toolchains/cxx/arm-browser/modal-focus/removal.py';spec2=importlib.util.spec_from_file_location('removal_recipe',recipe_path);recipe=importlib.util.module_from_spec(spec2);spec2.loader.exec_module(recipe);changed=recipe.transform({n:(src/n).read_text()for n in recipe.PINS})
  for n,text in changed.items():
   if (a.shadow/recipe.relative(n)).read_text()!=text:raise ValueError('exact approved shadow sources required')
 original=(src/'Node.cpp').read_text();remove=focus.between(original,'void Node::remove(bool suppress_observers)','\n// https://dom.spec.whatwg.org/#concept-node-replace');removed=focus.between(original,'void Node::removed_from(Node*, Node&)','\n// https://dom.spec.whatwg.org/#concept-node-move-ext')
 shadow=(src/'ShadowRoot.cpp');assert focus.sha(shadow)=='6b70624932ed1cc126abc36d0f1e67053cee5c4bd6accbb24701b6a9ba3ade53'
 shadow_parent=focus.between(shadow.read_text(),'EventTarget* ShadowRoot::get_parent(Event const& event)','\n// https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#dom-shadowroot-innerhtml')
 ancestry=focus.between(original,'bool Node::is_shadow_including_descendant_of(Node const& other) const','\n// https://dom.spec.whatwg.org/#concept-shadow-including-ancestor')
 input_path=src/'HTMLInputElement.cpp';assert focus.sha(input_path)=='62b6d387516925ce8963070a75dda6670feaf0de0d1c6c150d47e322aa844800'
 input_text=input_path.read_text()
 input_methods=focus.between(input_text,'bool HTMLInputElement::is_focusable() const','\n// https://html.spec.whatwg.org/multipage/input.html#has-a-reversed-range')+focus.between(input_text,'void HTMLInputElement::did_lose_focus()','\nvoid HTMLInputElement::form_associated_element_attribute_changed')+focus.between(input_text,'void HTMLInputElement::commit_pending_changes()','\n// https://www.w3.org/TR/css-ui-4/#input-rules')
 body=focus.assemble(src).replace('int main(){','int focus_contract_main(){')+'\nnamespace DOM{'+remove+shadow_parent+ancestry+'}\nnamespace HTML{'+input_methods+'}\n'


 if changed:
  old_removed=focus.between(original,'void Node::removed_from(Node*, Node&)','\n// https://dom.spec.whatwg.org/#concept-node-move-ext');new_removed=focus.between(changed['Node.cpp'],'void Node::removed_from(Node*, Node&)','\n// https://dom.spec.whatwg.org/#concept-node-move-ext');assert body.count(old_removed)==1;body=body.replace(old_removed,new_removed)
  old_focus=focus.between((src/'Focus.cpp').read_text(),'void run_focusing_steps(','\n// https://html.spec.whatwg.org/multipage/interaction.html#unfocusing-steps');new_focus=focus.between(changed['Focus.cpp'],'void run_focusing_steps(','\n// https://html.spec.whatwg.org/multipage/interaction.html#unfocusing-steps');assert body.count(old_focus)==1;body=body.replace(old_focus,new_focus)
 doc_text=changed['Document.cpp']if changed else(src/'Document.cpp').read_text();setter=focus.between(doc_text,'void Document::fixup_focus_after_removal('if changed else'void Document::set_focused_area(GC::Ptr<Node> node)','\nvoid Document::set_active_element(').replace('set_focused_area(', 'native_set_focused_area(')
 # The real setter body runs too. Only its member name is changed so the
 # callback-free focusing fixture retains its separate simple setter.
 body=body.replace('void set_focused_area(GC::Ptr<Node>p){focused=p;}', 'void set_focused_area(GC::Ptr<Node>p){focused=p;}GC::Ptr<Node>&m_focused_area=focused;enum class FocusUpdateReason{Normal,Removal};void native_set_focused_area(GC::Ptr<Node>);void native_set_focused_area(GC::Ptr<Node>,FocusUpdateReason);void fixup_focus_after_removal(Badge<Node>,Node const&);struct Editing{GC::Ptr<Node>active;void set_active_contenteditable_element(GC::Ptr<Node>p){active=p;}}editing;Editing*m_editing_host_manager=&editing;HTML::Window*window(){return m_window;}unsigned active_updates=0;void update_active_element(){++active_updates;}struct Paintable{void set_needs_display(){}};Paintable*paintable(){return nullptr;}')
 body=body.replace('using u32=unsigned;', 'template<class T>struct Badge{};namespace CSS{enum class PseudoClass{Focus,FocusWithin,FocusVisible};}enum class ScrollLogicalPosition{Nearest};namespace Bindings{using ::ScrollLogicalPosition;}struct ScrollIntoViewOptions{ScrollLogicalPosition block,inline_;};namespace HTML{namespace Task{enum class Source{UserInteraction};}}\nusing u32=unsigned;')
 body=body.replace('struct Element:Node{', 'struct Element:Node{template<class F>void queue_an_element_task(HTML::Task::Source,F&&){}int scroll_into_view(ScrollIntoViewOptions){return 0;}')
 body+='\nnamespace DOM{Node*find_common_ancestor(GC::Ptr<Node>a,GC::Ptr<Node>b){return a?&a->root():(b?&b->root():nullptr);}template<class...T>void invalidate_style_for_elements_affected_by_pseudo_class_change(T...){ }\n'+setter+'}\n'

 modal=(src/'HTMLDialogElement.cpp').read_text();save=''
 if changed:
  if not a.modal_shadow or focus.sha(a.modal_shadow)!='c27d1eceedf5c0df4e8bbef2f0256956d6ab9214b125cadbc1196094a2932b66':raise ValueError('compiled one-line modal shadow required')
  patched_modal=a.modal_shadow.read_text();save=focus.between(patched_modal,"    // 16. Set subject's previously focused element to the focused element.","    // 17. Let document be subject's node document.")
 close=focus.between(modal,"    // 12. If subject's previously focused element is not null, then:","    // 13. Queue an element task")
 body+='\nvoid run_focusing_steps(DOM::Node*n){run_focusing_steps(n,nullptr,FocusTrigger::Other);}\nstruct Modal:DOM::Element{GC::Ptr<DOM::Node>m_previously_focused_element;void save(){auto&subject=*this;'+save+'}\nvoid close(){bool was_modal=true;'+close+'}};\n'
 tests=('static constexpr bool repaired='+('true'if changed else'false')+';\n')+r'''
static DOM::Node*reentrant_target;static unsigned reentrant_calls;static void reentrant_change(){++reentrant_calls;if(reentrant_target&&reentrant_target->parent())reentrant_target->remove(false);}
int main(int argc,char**argv){if(argc!=2)return 99;DOM::Document doc;HTML::Window window;doc.m_window=&window;DOM::Element row,other,parent;doc.body_node.attach(parent);parent.attach(row);parent.attach(other);row.tab=true;
char mode=argv[1][0];window.nav.focus_changed=true;doc.editing.active=&row;
if(mode=='f'||mode=='t'||mode=='k'){DOM::Element input;parent.attach(input);input.tab=other.tab=true;doc.focused=&input;if(mode=='k'){other.remove(false);run_focusing_steps(&row,&other,FocusTrigger::Other);if(doc.focused.ptr()!=&row)return 33;key(doc);return window_keys==1?0:34;}row.remove(false);if(mode=='f')run_focusing_steps(&row,&other,FocusTrigger::Other);else run_focusing_steps(nullptr,&row,FocusTrigger::Other);auto*expected=repaired?(mode=='f'?&other:&input):&row;if(doc.focused.ptr()!=expected)return 35;key(doc);return window_keys==(repaired?1u:0u)?(repaired?0:(mode=='f'?47:48)):36;}
if(mode=='r'||mode=='j'||mode=='h'||mode=='z'){Modal outer,inner;HTML::HTMLInputElement first,second;parent.attach(outer);outer.attach(first);doc.body_node.tab=true;doc.focused=mode=='h'?&doc.body_node:(mode=='z'?nullptr:&row);outer.save();run_focusing_steps(&first,nullptr,FocusTrigger::Other);if(mode=='r')row.remove(false);if(mode=='j'){outer.attach(inner);inner.attach(second);inner.save();run_focusing_steps(&second,nullptr,FocusTrigger::Other);inner.close();inner.remove(false);}if(mode=='h')doc.body_node.remove(false);outer.close();if(outer.up)outer.remove(false);key(doc);return window_keys==(repaired?1u:0u)?(repaired?0:49):37;}
if(mode=='c'){HTML::HTMLInputElement input;parent.attach(input);doc.focused=&input;reentrant_target=&other;change_callback=reentrant_change;doc.native_set_focused_area(nullptr);return doc.focused.ptr()==nullptr&&change_events==1&&blur_events==0&&reentrant_calls==1&&other.parent()==nullptr&&!input.m_has_uncommitted_changes?0:32;}
if(mode=='i'||mode=='e'){HTML::HTMLInputElement input;parent.attach(input);doc.focused=&input;doc.editing.active=&input;if(mode=='e'){reentrant_target=&other;change_callback=reentrant_change;}input.remove(false);if(repaired&&(reentrant_calls||other.parent()!=&parent||!input.m_has_uncommitted_changes||doc.editing.active.ptr()!=nullptr||window.nav.focus_changed))return 39;if(input.layout_node()!=nullptr||!input.is_focusable()||doc.focused.ptr()!=(repaired?nullptr:&input))return 30;key(doc);return window_keys==(repaired?1u:0u)&&change_events==0?(repaired?0:46):31;}
if(mode=='s'){DOM::ShadowRoot shadow;DOM::Element child;parent.attach(shadow);shadow.up=nullptr;shadow.shadow_host=&parent;shadow.attach(child);child.tab=true;doc.focused=&child;key(doc);if(window_keys!=1)return 20;window_keys=0;parent.remove(false);if(child.layout_node()!=nullptr||doc.focused.ptr()!=(repaired?nullptr:&child))return 21;key(doc);return window_keys==(repaired?1u:0u)?(repaired?0:44):22;}
if(mode=='b'){doc.focused=&doc.body_node;doc.body_node.remove(false);if(doc.body()!=nullptr||doc.focused.ptr()!=(repaired?nullptr:&doc.body_node))return 23;key(doc);return window_keys==(repaired?1u:0u)?(repaired?0:45):24;}
if(mode=='n'){doc.focused=nullptr;row.remove(false);return doc.focused.ptr()==nullptr?0:25;}
if(mode=='u'){doc.focused=&row;other.remove(false);if(doc.focused.ptr()!=&row||row.layout_node()==nullptr)return 10;key(doc);return window_keys==1?0:11;}
if(mode=='v'){doc.focused=nullptr;other.remove(false);key(doc);return window_keys==1?0:12;}
doc.focused=&row;if(mode=='a')parent.remove(false);else row.remove(false);
if(repaired&&(window.nav.focus_changed||doc.editing.active.ptr()!=nullptr||change_events||blur_events))return 38;
if(row.layout_node()!=nullptr)return 13;
// Actual Element::is_focusable still returns true after actual removal cleared
// layout and disconnected this tabindex node. A live focused pointer survives.
if(!row.is_focusable())return 14;if(doc.focused.ptr()!=(repaired?nullptr:&row))return 15;
key(doc);if(window_keys!=(repaired?1u:0u))return 16;
// Desired synchronous removal fixup is absent: red, no rescue/fallback input.
return repaired?0:(mode=='a'?43:42);}
'''
 out.mkdir(parents=True)
 for name in PINS:(out/name).write_bytes((src/name).read_bytes())
 cpp=out/'actual.cpp';cpp.write_text(body+tests);(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'focus-helper.py').write_bytes((HERE/'reopen_focus_contract.py').read_bytes());(out/'fixture.cpp').write_bytes((HERE/'fixtures/reopen-focus.cpp').read_bytes());binary=out/'actual';env={'PATH':'/usr/bin:/bin','LD_LIBRARY_PATH':str(ROOT/'artifacts/cxx/work/host/usr/lib/aarch64-linux-gnu')};argv=[str(compiler),'--target=aarch64-linux-gnu','-std=c++20','-fno-rtti','-nostdinc++','-nostdlib++',str(cpp),'-o',str(binary)]
 run=subprocess.run(argv,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/'compile.log').write_bytes(run.stdout)
 if run.returncode:raise SystemExit('fixture compile failed; retained')
 rows=[]
 for case,expected in [('direct',42),('ancestor',43),('unrelated',0),('viewport',0),('shadow',44),('body',45),('null',0),('input',46),('commit',0),('event-reentrancy',46),('fallback-connected',47),('target-null-fallback-detached',48),('keep-connected-target',0),('reopen-prior-row',49),('joined-nested-modal',49),('html-body-prior-removal',49),('zero-previous-viewport',49)]:
  expected=0 if changed else expected
  run=subprocess.run([str(binary),case[0]],env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(case+'.log')).write_bytes(run.stdout);rows.append({'case':case,'exit':run.returncode,'expected':expected})
  if run.returncode!=expected:raise SystemExit('unexpected original removal contract; retained')

 if changed:
  mutants=[('missing-disconnected-guard',body.replace(new_focus,old_focus),'r',37),('naive-removal-setter',body.replace('native_set_focused_area(nullptr, FocusUpdateReason::Removal);','native_set_focused_area(nullptr, FocusUpdateReason::Normal);'),'e',39),('detached-fallback-allowed',body.replace('    if (is_disconnected_element(new_focus_target))\n        return;',''),'t',35),('fallback-bypassed',body.replace('    if (is_disconnected_element(new_focus_target))\n        new_focus_target = nullptr;','    if (is_disconnected_element(new_focus_target))\n        return;'),'f',35)]
  for name,mutant,mode,expected in mutants:
   if mutant==body:raise ValueError('mutation preimage missing')
   path=out/(name+'.cpp');path.write_text(mutant+tests);program=out/name;command=argv[:];command[command.index(str(cpp))]=str(path);command[command.index(str(binary))]=str(program)
   run=subprocess.run(command,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-compile.log')).write_bytes(run.stdout)
   if run.returncode:raise SystemExit('mutant fixture compile failed; retained')
   run=subprocess.run([str(program),mode],env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-run.log')).write_bytes(run.stdout);rows.append({'mutant':name,'exit':run.returncode,'expected':expected,'source_sha256':focus.sha(path),'binary_sha256':focus.sha(program)})
   if run.returncode!=expected:raise SystemExit('mutation failed to reject at expected boundary; retained')
 (out/'result.json').write_text(json.dumps({'scope':__doc__,'shadow':{n:hashlib.sha256(t.encode()).hexdigest()for n,t in changed.items()}if changed else None,'modal_shadow':focus.sha(a.modal_shadow)if a.modal_shadow else None,'inputs':PINS,'source_sha256':focus.sha(cpp),'binary_sha256':focus.sha(binary),'argv':argv,'cases':rows},indent=2)+'\n');print(json.dumps(rows))
if __name__=='__main__':main()
