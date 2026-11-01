#!/usr/bin/env python3
"""ARM source isolation of pinned modal open/close restoration; no engine edit.

Executes the complete production show_a_modal_dialog and its close restoration
block with inert surrounding services. A counterfactual implements its missing
step16 in the generated fixture only. This is not live guest focus evidence.
"""
import argparse,hashlib,json,os,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('output',type=Path);p.add_argument('--patched-source',type=Path);a=p.parse_args();out=a.output.absolute();source=a.source.resolve()
 if os.uname().machine!='aarch64' or out.resolve()!=out or out.exists() or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh owned ARM output required')
 if sha(source)!='79f9716fdf923aee210ec6d7dcbab8473ab2669371f1672690ba07a596b4d8ce':raise ValueError('native099 source required')
 compiler=ROOT/'artifacts/cxx/work/host/usr/lib/llvm-19/bin/clang++'
 if sha(compiler)!='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1':raise ValueError('pinned ARM compiler required')
 text=source.read_text();start=text.index('WebIDL::ExceptionOr<void> HTMLDialogElement::show_a_modal_dialog(');end=text.index('\n// https://html.spec.whatwg.org/multipage/interactive-elements.html#dom-dialog-close',start);opened=text[start:end]
 start=text.index('    // 12. If subject\'s previously focused element is not null, then:');end=text.index('    // 13. Queue an element task',start);restored=text[start:end]
 prefix=r'''
using String=const char*;constexpr String operator""_string(const char*s,decltype(sizeof(0))){return s;}constexpr String operator""_utf16(const char*s,decltype(sizeof(0))){return s;}
template<class T>T&& move(T&t){return static_cast<T&&>(t);}
namespace GC{template<class T>struct Ptr{T*p{};Ptr()=default;Ptr(decltype(nullptr)){};Ptr(T*v):p(v){};Ptr(T&v):p(&v){};operator T*()const{return p;}T*operator->()const{return p;}operator bool()const{return p;}};template<class T>Ptr(T&)->Ptr<T>;}
template<class...Ts>struct Variant{template<class T>Variant(T){}template<class T>Variant&operator=(T){return *this;}template<class T>T get(){return {};}};
namespace WebIDL{template<class T>struct ExceptionOr{int error{};};struct InvalidStateError{static ExceptionOr<void>create(int&,String){return {1};}};}
namespace DOM{struct Node{bool connected=true;bool is_shadow_including_inclusive_descendant_of(DOM::Node const&)const{return true;}};struct Element:Node{};struct Document;}
enum class PopoverVisibilityState{Hidden,Showing};enum class IsPopover{No};enum class FocusPreviousElement{No};enum class FireEvents{Yes};namespace AttributeNames{constexpr int open=1;}namespace EventNames{constexpr int beforetoggle=1;}
struct ToggleEventInit{bool cancelable{};String old_state{},new_state{};GC::Ptr<DOM::Element>source;};struct ToggleEvent{static int create(int&,int,ToggleEventInit&&){return 0;}};
struct HTMLDialogElement;struct HTMLElement:DOM::Element{};
namespace DOM{struct Document{Node*focused{};bool active=true;struct Layer{bool contains(HTMLDialogElement&){return false;}}layer;bool is_fully_active(){return active;}Layer&top_layer_elements(){return layer;}void add_an_element_to_the_top_layer(HTMLDialogElement&){};GC::Ptr<Node>focused_area(){return focused;}int showing_hint_popover_list(){return 0;}int showing_auto_popover_list(){return 0;}};}
struct HTMLDialogElement:HTMLElement{DOM::Document storage;DOM::Document&doc;HTMLDialogElement(DOM::Document*shared=nullptr):doc(shared?*shared:storage){}DOM::Node input;bool open=false,m_is_modal=false,connected=true,cancel=false;bool m_close_watcher=true;GC::Ptr<DOM::Node>m_previously_focused_element;int r{};int&realm(){return r;}DOM::Document&document(){return doc;}bool has_attribute(int){return open;}bool is_connected(){return connected;}PopoverVisibilityState popover_visibility_state(){return PopoverVisibilityState::Hidden;}bool dispatch_event(int){return !cancel;}void queue_a_dialog_toggle_event_task(String,String,GC::Ptr<DOM::Element>){};void set_attribute_value(int,String){open=true;}void set_is_modal(bool b){m_is_modal=b;}void run_dialog_focusing_steps(){doc.focused=&input;}WebIDL::ExceptionOr<void>show_a_modal_dialog(HTMLDialogElement&,GC::Ptr<DOM::Element>);void close_focus(){bool was_modal=m_is_modal;
'''
 middle='\n}};\nstatic void run_focusing_steps(GC::Ptr<DOM::Node>);\n'
 # The production close block invokes this existing free function. Its stub
 # records the selected target only; native Focus.cpp is outside this test.
 prefix=prefix.replace('struct HTMLDialogElement;struct HTMLElement', 'static DOM::Node* restored_target;static void run_focusing_steps(GC::Ptr<DOM::Node>p){restored_target=p;}\nstruct HTMLDialogElement;struct HTMLElement')
 support=r'''
template<class T>GC::Ptr<HTMLElement>topmost_popover_ancestor(T,int,decltype(nullptr),IsPopover){return {};}
template<class T>void hide_all_popovers_until(T,FocusPreviousElement,FireEvents){}
#define VERIFY(x) do{if(!(x))__builtin_trap();}while(0)
'''
 suffix=r'''
int main(){HTMLDialogElement dialog;DOM::Node old;dialog.doc.focused=&old;
auto result=dialog.show_a_modal_dialog(dialog,nullptr);if(result.error||dialog.doc.focused!=&dialog.input)return 10;
dialog.close_focus();if(restored_target!=&old)return 42;if(dialog.m_previously_focused_element)return 43;
// An already-open modal must not replace the original target.
dialog.m_previously_focused_element=&old;dialog.show_a_modal_dialog(dialog,nullptr);if(dialog.m_previously_focused_element.p!=&old)return 44;
// Nested modal targets are independently saved in the same document.
HTMLDialogElement outer;outer.doc.focused=&old;outer.show_a_modal_dialog(outer,nullptr);HTMLDialogElement inner(&outer.doc);inner.show_a_modal_dialog(inner,nullptr);inner.close_focus();if(restored_target!=&outer.input)return 47;outer.close_focus();if(restored_target!=&old)return 48;
// Rejected and canceled opens must not focus or save a new target.
HTMLDialogElement rejected;rejected.connected=false;rejected.doc.focused=&old;if(!rejected.show_a_modal_dialog(rejected,nullptr).error||rejected.doc.focused!=&old||rejected.m_previously_focused_element)return 45;
HTMLDialogElement canceled;canceled.cancel=true;canceled.doc.focused=&old;if(canceled.show_a_modal_dialog(canceled,nullptr).error||canceled.doc.focused!=&old||canceled.m_previously_focused_element)return 46;
return 0;}
'''
 out.mkdir(parents=True);(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'HTMLDialogElement.cpp').write_bytes(source.read_bytes());rows=[]
 fixed=opened.replace('// FIXME: 16. Set subject\'s previously focused element to the focused element.','// 16. Set subject\'s previously focused element to the focused element.\n    subject.m_previously_focused_element = subject.document().focused_area();')
 assert fixed!=opened
 if a.patched_source:
  expected=text.replace("    // FIXME: 16. Set subject's previously focused element to the focused element.","    // 16. Set subject's previously focused element to the focused element.\n    subject.m_previously_focused_element = subject.document().focused_area();")
  actual=a.patched_source.read_text()
  if actual!=expected:raise ValueError('shadow must contain exactly the approved assignment')
  (out/'shadow-source.cpp').write_bytes(a.patched_source.read_bytes());start=actual.index('WebIDL::ExceptionOr<void> HTMLDialogElement::show_a_modal_dialog(');fixed=actual[start:actual.index('\n// https://html.spec.whatwg.org/multipage/interactive-elements.html#dom-dialog-close',start)]
 late=opened.replace('    subject.run_dialog_focusing_steps();','    subject.run_dialog_focusing_steps();\n    subject.m_previously_focused_element = subject.document().focused_area();')
 for name,body,expected in [('original',opened,42),('actual-shadow'if a.patched_source else'missing-step16-counterfactual',fixed,0),('wrong-save-after-focus',late,42)]:
  cpp=out/(name+'.cpp');cpp.write_text(prefix+restored+middle+support+body+suffix);binary=out/name;argv=[str(compiler),'--target=aarch64-linux-gnu','-std=c++20','-nostdinc++','-nostdlib++',str(cpp),'-o',str(binary)];env={'PATH':'/usr/bin:/bin','LD_LIBRARY_PATH':str(ROOT/'artifacts/cxx/work/host/usr/lib/aarch64-linux-gnu')}
  run=subprocess.run(argv,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-compile.log')).write_bytes(run.stdout)
  if run.returncode:raise SystemExit('fixture compile failed; retained')
  run=subprocess.run([str(binary)],env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-run.log')).write_bytes(run.stdout);rows.append({'case':name,'argv':argv,'exit':run.returncode,'expected':expected,'source_sha256':sha(cpp),'binary_sha256':sha(binary)})
  if run.returncode!=expected:raise SystemExit('unexpected contract result; retained')
 (out/'result.json').write_text(json.dumps({'scope':__doc__,'input_sha256':sha(source),'checker_sha256':sha(Path(__file__)),'cases':rows},indent=2)+'\n');print(json.dumps(rows))
if __name__=='__main__':main()
