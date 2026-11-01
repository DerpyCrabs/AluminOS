"""Prepare/compile owned no-event removal and disconnected-focus shadow sources."""
import argparse,hashlib,importlib.util,json,os,shlex,subprocess
from pathlib import Path
PINS={'Node.cpp':'ea211e78f8208663e5a2e1e166e33af8aec22b8ded0a2accf70c163ca8cbf99e','Document.cpp':'9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f','Document.h':'4b215c82540dac2559f9a123819726e5ca2e8f6f598824f282a7d5c6fda0e33f','Focus.cpp':'707b82e7d31681da49098037f87812045cbff35e54265cc49133518723a43a97'}
DATABASE='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
OLD='/home/crab/Projects/AluminOS-closure15-normal01/work'
INHERITED_RECIPE='c6066f96924c0a17c8c456b501eab068c95c56ec5a4cf68e7d0a606c89047225'
INHERITED_DOCUMENT='c13702d5c56e31bd78a58758eb24548322d68da6a75ae7721acb81ce39177b64'
INHERITED_PATH=Path(__file__).resolve().parents[4]/'toolchains/cxx/shadow-invalidation/prepare.py'
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def replace(text,old,new):
 if text.count(old)!=1:raise ValueError('unique source preimage required')
 return text.replace(old,new)
def relative(name):return 'Libraries/LibWeb/'+('HTML/'if name=='Focus.cpp'else'DOM/')+name
def inherited_document(text):
 if sha(INHERITED_PATH)!=INHERITED_RECIPE:raise ValueError('pinned inherited style recipe required')
 spec=importlib.util.spec_from_file_location('inherited_style',INHERITED_PATH);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);result=module.transform(text)
 if hashlib.sha256(result.encode()).hexdigest()!=INHERITED_DOCUMENT:raise ValueError('inherited candidate Document differs')
 return result
def transform(original):
 if set(original)!=set(PINS)or any(hashlib.sha256(original[n].encode()).hexdigest()!=pin for n,pin in PINS.items()):raise ValueError('native099 source set required')
 result=dict(original)
 result['Document.cpp']=inherited_document(original['Document.cpp'])
 result['Node.cpp']=replace(result['Node.cpp'],'void Node::removed_from(Node*, Node&)\n{','void Node::removed_from(Node*, Node&)\n{\n    document().fixup_focus_after_removal({}, *this);')
 result['Document.h']=replace(result['Document.h'],'    void set_focused_area(GC::Ptr<Node>);','    void set_focused_area(GC::Ptr<Node>);\n    void fixup_focus_after_removal(Badge<Node>, Node const&);')
 result['Document.h']=replace(result['Document.h'],'    void update_active_element();','    enum class FocusUpdateReason { Normal, Removal };\n    void set_focused_area(GC::Ptr<Node>, FocusUpdateReason);\n    void update_active_element();')
 opening='void Document::set_focused_area(GC::Ptr<Node> node)\n{'
 replacement='''void Document::fixup_focus_after_removal(Badge<Node>, Node const& removed_node)
{
    if (m_focused_area.ptr() != &removed_node)
        return;
    set_focused_area(nullptr, FocusUpdateReason::Removal);
    if (m_window)
        m_window->navigation()->set_focus_changed_during_ongoing_navigation(false);
}

void Document::set_focused_area(GC::Ptr<Node> node)
{
    set_focused_area(node, FocusUpdateReason::Normal);
}

void Document::set_focused_area(GC::Ptr<Node> node, FocusUpdateReason reason)
{'''
 result['Document.cpp']=replace(result['Document.cpp'],opening,replacement)
 result['Document.cpp']=replace(result['Document.cpp'],'''    if (auto* old_focused_element = as_if<Element>(old_focused_area.ptr()))
        old_focused_element->did_lose_focus();''','''    if (reason == FocusUpdateReason::Normal) {
        if (auto* old_focused_element = as_if<Element>(old_focused_area.ptr()))
            old_focused_element->did_lose_focus();
    } else {
        // Removal fixup must not commit changes or fire focus events.
        m_editing_host_manager->set_active_contenteditable_element(nullptr);
    }''')
 result['Focus.cpp']=replace(result['Focus.cpp'],'void run_focusing_steps(DOM::Node* new_focus_target, DOM::Node* fallback_target, FocusTrigger focus_trigger)\n{','''void run_focusing_steps(DOM::Node* new_focus_target, DOM::Node* fallback_target, FocusTrigger focus_trigger)
{
    auto is_disconnected_element = [](DOM::Node const* target) {
        return target && is<DOM::Element>(*target) && !target->is_connected();
    };
    if (is_disconnected_element(new_focus_target))
        new_focus_target = nullptr;''')
 comment='    // 3. If new focus target is a navigable container with non-null content navigable, then set new focus target to the content navigable\'s active document.'
 result['Focus.cpp']=replace(result['Focus.cpp'],comment,'    if (is_disconnected_element(new_focus_target))\n        return;\n\n'+comment)
 return result
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('sdk',type=Path);p.add_argument('database',type=Path);p.add_argument('output',type=Path);p.add_argument('--prepare-only',action='store_true');p.add_argument('--document-only',action='store_true');a=p.parse_args();src=a.source.resolve();sdk=a.sdk.resolve();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or out.is_relative_to(sdk):raise ValueError('fresh external ARM shadow output required')
 if sha(a.database)!=DATABASE:raise ValueError('pinned original database required')
 compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
 if sha(compiler)!=COMPILER:raise ValueError('pinned compiler required')
 original={n:(src/n).read_text()for n in PINS};changed=transform(original);out.mkdir(parents=True);(out/'recipe.py').write_bytes(Path(__file__).read_bytes());sources={}
 (out/'inherited-recipe.py').write_bytes(INHERITED_PATH.read_bytes());(out/'inherited-Document.cpp').write_text(inherited_document(original['Document.cpp']))
 for name,text in changed.items():
  path=out/'source'/relative(name);path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text);old=out/'original'/relative(name);old.parent.mkdir(parents=True,exist_ok=True);old.write_text(original[name]);sources[name]={'original':PINS[name],'shadow':sha(path)}
 rows=[];database=json.loads(a.database.read_text())
 if not a.prepare_only:
  for name in (['Document.cpp']if a.document_only else['Node.cpp','Document.cpp','Focus.cpp']):
   selected=[r for r in database if r['file']==OLD+'/native-source/ladybird/'+relative(name)]
   if len(selected)!=1:raise ValueError('one original TU command required')
   row=selected[0];args=[x.replace(OLD,str(sdk))for x in shlex.split(row['command'])]
   if args[0]!=str(compiler)or [x for x in args if x.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']or args.count('-c')!=1 or args.count('-o')!=1:raise ValueError('native compile contract differs')
   args.insert(1,'-I'+str(out/'source/Libraries'));args[args.index('-c')+1]=str(out/'source'/relative(name));obj=out/(name+'.o');args[args.index('-o')+1]=str(obj);cwd=row['directory'].replace(OLD,str(sdk));(out/(name+'-command.json')).write_text(json.dumps({'original':row,'argv':args,'cwd':cwd},indent=2)+'\n')
   with(out/(name+'-compile.log')).open('wb')as log:run=subprocess.run(args,cwd=cwd,env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')},stdout=log,stderr=subprocess.STDOUT)
   rows.append({'name':name,'exit':run.returncode,'object_sha256':sha(obj)if run.returncode==0 else None,'object_bytes':obj.stat().st_size if run.returncode==0 else None})
   if run.returncode:break
 result={'scope':__doc__,'recipe_sha256':sha(Path(__file__)),'inherited_document_sha256':INHERITED_DOCUMENT,'inherited_recipe_sha256':INHERITED_RECIPE,'database_sha256':DATABASE,'compiler_sha256':COMPILER,'sources':sources,'compiles':rows,'input_unchanged':all(sha(src/n)==pin for n,pin in PINS.items()),'archive_or_candidate_modified':False};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
 if any(r['exit']for r in rows):raise SystemExit('shadow compile failed; retained')
if __name__=='__main__':main()
