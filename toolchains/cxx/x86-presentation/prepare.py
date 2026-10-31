"""Prepare isolated x86 LibWeb objects; never enable the ARM surface ABI."""
import argparse
import difflib
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
sys.dont_write_bytecode=True
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[2]
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
DATABASE='618b8a2fed59a45cb8dea27a8329104615532868b4713c422d7e36c5229c60c1'
DOCUMENT_COMMAND='dcf36d6c75f43b394ded93542322f9dff8399a85e32df61cb479a818f2ad6c44'
AR='facf5c7b3ec9d3d7da68c75901e1bf70a22ce7293263623394caff366d284b59'
PARENT='825f8ca0b46eabaf84f088564397a98c2cf04f16c7c7c403b532594672c9dabe'
WEB='35293f5fc4242ed2e38b81c0a08eb06253fa42ca05901c86f7bd41b9d81c6dcb'
COMPONENTS={
    'renderer':('Libraries/LibWeb/HTML/RenderingThread.cpp','89485d804ec6bd54566582cc4bd9afcb9a68375b81288bcbc562bdf924759995','RenderingThread.cpp.o','30276b27990138152862689d365c7e21b7832e72568f8ef3e21b97975fb46dcf'),
    'document':('Libraries/LibWeb/DOM/Document.cpp','9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f','Document.cpp.o','6c26e7a5a80d72e61a65585152a38790d5d83b741c0d6f7eebee69e0f5019e03'),
}


def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
shadow=load('x86_shared_shadow',ROOT/'toolchains/cxx/shadow-invalidation/prepare.py')


def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def record(path,value):Path(path).write_text(json.dumps(value,indent=2)+'\n')


def capacity_module():
    # The preserved capacity packager uses a sibling named prepare. Bind that
    # exact module only while importing it, without changing shared recipes.
    previous=sys.modules.get('prepare')
    sys.modules['prepare']=load('x86_capacity_prepare',ROOT/'toolchains/cxx/native-capacity/prepare.py')
    try:return load('x86_capacity_package',ROOT/'toolchains/cxx/native-capacity/package.py')
    finally:
        if previous is None:sys.modules.pop('prepare',None)
        else:sys.modules['prepare']=previous


def authenticate_parent(sdk,parent):
    capacity=capacity_module();descriptor=capacity.verify(parent,PARENT)
    if sha(parent/'liblagom-web.a')!=WEB:raise ValueError('pinned base Web archive required')
    if sha(sdk/'host/usr/lib/llvm-19/bin/llvm-ar')!=AR:raise ValueError('pinned archive tool required')
    members=capacity.archive_members(parent/'liblagom-web.a')
    for _,_,member,expected in COMPONENTS.values():
        selected=[row for row in members if row['name']==member]
        if len(selected)!=1 or selected[0]['sha256']!=expected:raise ValueError('base member identity differs')
    return descriptor,members


def dependencies(args,cwd,output,env):
    probe=args.copy();probe[probe.index('-o')+1]='/dev/null'
    probe+=['-M','-MT','x86-presentation','-MF',str(output/'dependencies.d')]
    record(output/'dependency-command.json',probe)
    with (output/'dependency.log').open('wb') as log:subprocess.run(probe,cwd=cwd,env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    text=(output/'dependencies.d').read_text().replace('\\\n',' ')
    names=shlex.split(text.split(':',1)[1]);files={}
    for name in names:
        path=Path(name)
        if not path.is_absolute():path=Path(cwd)/path
        path=path.resolve(strict=True)
        if not path.is_file():raise ValueError('regular dependency required')
        files[str(path)]={'sha256':sha(path),'bytes':path.stat().st_size}
    if not files:raise ValueError('empty dependency closure')
    record(output/'dependencies.json',files)
    return files


def renderer(text):
    anchor='''                    if (m_exit)
                        break;
                }

                if (m_cached_display_list && m_backing_stores.is_valid()) {'''
    if text.count(anchor)!=1 or text.count('while (m_queued_rasterization_tasks > 1 && !m_exit)')!=1:
        raise ValueError('exact legacy compositor preimage required')
    if 'ALUMINOS_NATIVE_SURFACES' in text:raise ValueError('legacy snapshot compositor required')
    shared=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp').read_text()
    begin=shared.index('                    if (!m_command_queue.is_empty()) {')
    end=shared.index('\n#endif',begin)
    guard=shared[begin:end]
    expected='''                    if (!m_command_queue.is_empty()) {
                        if (!m_needs_present)
                            m_pending_viewport_rect = viewport_rect;
                        m_needs_present = true;
                        continue;
                    }'''
    if guard!=expected:raise ValueError('shared production handoff guard changed')
    replacement=anchor.replace('                }\n\n',
        '                    // Consume commands queued during presentation wait before paint.\n'+guard+'\n                }\n\n',1)
    return text.replace(anchor,replacement)


def transformed(component,text):
    return renderer(text) if component=='renderer' else shadow.transform(text)


def compositor(text):
    start=text.index('    void compositor_loop()\n');end=text.index('\nprivate:',start)
    return text[start:end]


def source_path(sdk,component):
    if component=='document':return sdk/'build/x86_64-browser-interaction/source'/COMPONENTS[component][0]
    return sdk/'native-source/ladybird'/COMPONENTS[component][0]


def command(sdk,component,source,obj):
    database=sdk/'build/x86_64-browser/compile_commands.json'
    if sha(database)!=DATABASE:raise ValueError('pinned x86 compile database required')
    relative=COMPONENTS[component][0]
    rows=[row for row in json.loads(database.read_text()) if row['file'].endswith('/'+relative)]
    if len(rows)!=1:raise ValueError('one exact LibWeb compile row required')
    row=rows[0];original=shlex.split(row['command']);compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
    if component=='document':
        selected=sdk/'build/x86_64-browser-interaction/compile-Document.cpp.command.json'
        if sha(selected)!=DOCUMENT_COMMAND:raise ValueError('authenticated interaction Document command required')
        original=json.loads(selected.read_text())
    if original[0]!=str(compiler) or sha(compiler)!=COMPILER:raise ValueError('pinned compiler required')
    if [arg for arg in original if arg.startswith('--target=')]!=['--target=x86_64-unknown-aluminos']:
        raise ValueError('x86 target required')
    if not all(arg in original for arg in ('-ffreestanding','-mno-red-zone','-mcmodel=kernel','-march=x86-64')):
        raise ValueError('existing x86 kernel ABI required')
    if any('ALUMINOS_NATIVE_SURFACES' in arg for arg in original):raise ValueError('ARM surface ABI is not admitted')
    if original.count('-c')!=1 or original.count('-o')!=1:raise ValueError('one source/output required')
    if original[original.index('-c')+1]!=str(source_path(sdk,component)):raise ValueError('actual predecessor source path required')
    args=original.copy();args[args.index('-c')+1]=str(source);args[args.index('-o')+1]=str(obj)
    return row,original,args


def prepare(sdk,component,output,parent):
    if output.exists() or output.is_relative_to(sdk):raise ValueError('new external output required')
    relative,source_hash,member,old_member=COMPONENTS[component]
    source=source_path(sdk,component)
    if source.is_symlink() or sha(source)!=source_hash:raise ValueError('authenticated x86 source required')
    descriptor,members=authenticate_parent(sdk,parent)
    output.mkdir(parents=True)
    original=source.read_text();fixed=transformed(component,original)
    copied=output/Path(relative).name;copied.write_text(fixed);(output/'original.cpp').write_text(original)
    obj=output/member;row,original_args,args=command(sdk,component,copied,obj)
    record(output/'original-command.json',original_args);record(output/'command.json',args)
    (output/'source.diff').write_text(''.join(difflib.unified_diff(original.splitlines(True),fixed.splitlines(True),fromfile='original/'+copied.name,tofile='patched/'+copied.name)))
    env=dict(os.environ,LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):env.pop(key,None)
    closure=dependencies(args,row['directory'],output,env)
    # Rebuild the actual predecessor with its original source path and flags.
    # This connects the authenticated SDK/header closure to the archived member.
    base_args=original_args.copy();base_obj=output/'base-rebuilt.o';base_args[base_args.index('-o')+1]=str(base_obj)
    record(output/'base-rebuild-command.json',base_args)
    with (output/'base-rebuild.log').open('wb') as log:subprocess.run(base_args,cwd=row['directory'],env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    if sha(base_obj)!=old_member:raise ValueError('SDK does not reproduce authenticated base member')
    with (output/'compile.log').open('wb') as log:subprocess.run(args,cwd=row['directory'],env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    data=obj.read_bytes()
    if len(data)<64 or data[:6]!=b'\x7fELF\x02\x01' or data[16:20]!=b'\x01\x00\x3e\x00':raise ValueError('x86 relocatable ELF required')
    if any(sha(Path(path))!=row['sha256'] for path,row in closure.items()):raise ValueError('compile dependency changed')
    record(output/'base-members.json',members)
    (output/'base-descriptor.json').write_bytes((parent/'descriptor.json').read_bytes())
    (output/'executed-prepare.py').write_bytes(Path(__file__).read_bytes())
    record(output/'provenance.json',{'architecture':'x86_64','component':component,'archive':'liblagom-web.a','member':member,
        'original_source_sha256':source_hash,'source_sha256':sha(copied),'object_sha256':sha(obj),'old_member_sha256':old_member,
        'compiler_sha256':COMPILER,'database_sha256':DATABASE,'command_sha256':sha(output/'command.json'),
        'predecessor_command_sha256':DOCUMENT_COMMAND if component=='document' else DATABASE,
        'parent_descriptor_sha256':PARENT,'parent_web_sha256':WEB,'llvm_ar_sha256':AR,
        'base_rebuilt_sha256':sha(base_obj),'dependencies_sha256':sha(output/'dependencies.json'),'dependency_count':len(closure),
        'recipe_sha256':sha(__file__),'shared_shadow_recipe_sha256':sha(shadow.__file__),
        'shared_renderer_sha256':sha(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp'),
        'original_unchanged':sha(source)==source_hash,'native_surface_abi':False,'legacy_queue_allowance':1})


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('sdk',type=Path);parser.add_argument('component',choices=COMPONENTS);parser.add_argument('output',type=Path);parser.add_argument('--parent',type=Path,required=True)
    options=parser.parse_args();prepare(options.sdk.resolve(strict=True),options.component,options.output.resolve(),options.parent.resolve(strict=True))
