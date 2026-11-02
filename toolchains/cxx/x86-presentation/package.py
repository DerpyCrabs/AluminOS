"""Offline x86 presentation/style derivative; all unrelated inputs stay exact."""
import argparse
import importlib.util
import json
import os
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache
import re
import shutil
import subprocess
import sys
sys.dont_write_bytecode=True
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('x86_presentation_prepare',HERE/'prepare.py')
prepare=importlib.util.module_from_spec(spec);spec.loader.exec_module(prepare)
sha,record=prepare.sha,prepare.record
ORIGINAL_COMMANDS={'renderer':'dd2182db7ecd9fc995db2c13d181f84d29596898760605026aeb91a55bae7bb9','document':prepare.DOCUMENT_COMMAND}


def validate_members(before,after,replacements):
    if [row['name'] for row in before]!=[row['name'] for row in after]:raise ValueError('archive member names/order changed')
    if any(sum(row['name']==name for row in before)!=1 for name in replacements):raise ValueError('one occurrence of each replacement required')
    if {a['name'] for a,b in zip(before,after) if a!=b}!=set(replacements):raise ValueError('unrelated or missing member change')
    if any(row['sha256']!=replacements[row['name']] for row in after if row['name'] in replacements):raise ValueError('replacement member hash differs')


def validate_rows(before,after):
    if any(set(row)!={'name','kind','sha256'} for row in after):raise ValueError('input row shape changed')
    if [(r['name'],r['kind']) for r in before]!=[(r['name'],r['kind']) for r in after]:raise ValueError('input names/order/kind changed')
    if [a['name'] for a,b in zip(before,after) if a!=b]!=['liblagom-web.a']:raise ValueError('only Web archive may change')


def authenticate(component,directory,live_headers=False):
    proof=json.loads((directory/'provenance.json').read_text())
    _,source_hash,member,old_member=prepare.COMPONENTS[component]
    expected={'architecture':'x86_64','component':component,'archive':'liblagom-web.a','member':member,
              'original_source_sha256':source_hash,'old_member_sha256':old_member,
              'compiler_sha256':prepare.COMPILER,'database_sha256':prepare.DATABASE,'llvm_ar_sha256':prepare.AR,
              'parent_descriptor_sha256':prepare.PARENT,'parent_web_sha256':prepare.WEB,
              'base_rebuilt_sha256':old_member,'native_surface_abi':False,'legacy_queue_allowance':1,'original_unchanged':True}
    if any(proof.get(key)!=value for key,value in expected.items()):raise ValueError('object provenance differs')
    for name,key in ((member,'object_sha256'),('original.cpp','original_source_sha256'),(member.removesuffix('.o'),'source_sha256'),
                     ('command.json','command_sha256'),('executed-prepare.py','recipe_sha256'),('dependencies.json','dependencies_sha256')):
        if sha(directory/name)!=proof[key]:raise ValueError('compiled evidence changed: '+name)
    data=(directory/member).read_bytes()
    if data[:6]!=b'\x7fELF\x02\x01' or data[16:20]!=b'\x01\x00\x3e\x00':raise ValueError('x86 relocatable object required')
    if sha(directory/'base-rebuilt.o')!=old_member:raise ValueError('predecessor reproduction changed')
    original=(directory/'original.cpp').read_text();fixed=prepare.transformed(component,original)
    if (directory/member.removesuffix('.o')).read_text()!=fixed:raise ValueError('exact shared fix required')
    if sha(directory/'original-command.json')!=ORIGINAL_COMMANDS[component]:raise ValueError('actual predecessor flags changed')
    original_args=json.loads((directory/'original-command.json').read_text());args=json.loads((directory/'command.json').read_text())
    for flag in ('-c','-o'):
        if original_args.count(flag)!=1 or args.count(flag)!=1:raise ValueError('one source/output required')
        original_args[original_args.index(flag)+1]=args[args.index(flag)+1]
    if original_args!=args:raise ValueError('compile flags changed')
    dependencies=json.loads((directory/'dependencies.json').read_text())
    if len(dependencies)!=proof['dependency_count'] or not dependencies:raise ValueError('dependency closure differs')
    if live_headers and any(sha(Path(path))!=row['sha256'] for path,row in dependencies.items()):raise ValueError('dependency header changed')
    return proof


def readonly(directory):
    for path in directory.rglob('*'):
        if path.is_file():path.chmod(0o444)
    for path in sorted((p for p in directory.rglob('*') if p.is_dir()),reverse=True):path.chmod(0o555)
    directory.chmod(0o555)


def build(sdk,parent,renderer,document,output,identity):
    if not re.fullmatch(r'[a-zA-Z0-9_-]+',identity) or output.exists():raise ValueError('new candidate output/safe identity required')
    if any(output.is_relative_to(p) for p in (sdk,parent,renderer,document)):raise ValueError('preserved inputs must remain separate')
    base,before=prepare.authenticate_parent(sdk,parent)
    proofs={component:authenticate(component,path,True) for component,path in (('renderer',renderer),('document',document))}
    output.mkdir(parents=True)
    for row in base['inputs']:shutil.copyfile(parent/row['name'],output/row['name'])
    evidence=output/'evidence';evidence.mkdir()
    shutil.copytree(parent/'evidence',evidence/'parent-evidence')
    shutil.copyfile(parent/'descriptor.json',evidence/'parent-descriptor.json')
    shutil.copyfile(parent/'liblagom-web.a',evidence/'parent-liblagom-web.a')
    for component,path in (('renderer',renderer),('document',document)):shutil.copytree(path,evidence/component)
    shutil.copytree(HERE,evidence/'recipe',ignore=shutil.ignore_patterns('__pycache__'))
    command=[str(sdk/'host/usr/lib/llvm-19/bin/llvm-ar'),'rDs',str(output/'liblagom-web.a'),str(renderer/'RenderingThread.cpp.o'),str(document/'Document.cpp.o')]
    env=dict(os.environ,LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    subprocess.run(command,env=env,check=True)
    capacity=prepare.capacity_module();after=capacity.archive_members(output/'liblagom-web.a')
    validate_members(before,after,{proof['member']:proof['object_sha256'] for proof in proofs.values()})
    rows=[dict(row,sha256=sha(output/row['name'])) for row in base['inputs']];validate_rows(base['inputs'],rows)
    record(evidence/'replacement-manifest.json',{'before':before,'after':after,'compiled':proofs,'archive_command':command,'llvm_ar_sha256':prepare.AR,'accepted':False,'guest_acceptance':False})
    records={p.relative_to(output).as_posix():sha(p) for p in sorted(evidence.rglob('*')) if p.is_file()}
    descriptor={'schema':1,'id':identity,'architecture':'x86_64','kind':'presentation-style-derivative','accepted':False,'guest_acceptance':False,
                'parent_descriptor_sha256':prepare.PARENT,'inputs':rows,'evidence':records,'packager_sha256':sha(__file__),
                'native_surface_abi':False,'legacy_queue_allowance':1}
    record(output/'descriptor.json',descriptor)
    verify(output,sha(output/'descriptor.json'))
    readonly(output)
    print(identity+'@'+sha(output/'descriptor.json'))


def verify(candidate,expected):
    if sha(candidate/'descriptor.json')!=expected:raise ValueError('candidate descriptor differs')
    value=json.loads((candidate/'descriptor.json').read_text())
    if any(value.get(key)!=wanted for key,wanted in {'schema':1,'architecture':'x86_64','kind':'presentation-style-derivative','accepted':False,'guest_acceptance':False,
                                                   'parent_descriptor_sha256':prepare.PARENT,'native_surface_abi':False,'legacy_queue_allowance':1}.items()):raise ValueError('explicit x86 derivative required')
    actual={}
    for path in candidate.rglob('*'):
        if path.is_symlink() or not (path.is_file() or path.is_dir()):raise ValueError('self-contained regular candidate required')
        if path.is_file() and path!=candidate/'descriptor.json':actual[path.relative_to(candidate).as_posix()]=sha(path)
    expected_files=dict(value['evidence'])
    for row in value['inputs']:
        if Path(row['name']).name!=row['name']:raise ValueError('unsafe input name')
        expected_files[row['name']]=row['sha256']
    if actual!=expected_files:raise ValueError('candidate bytes/file set changed')
    evidence=candidate/'evidence'
    if value['packager_sha256']!=sha(evidence/'recipe/package.py'):raise ValueError('packaging recipe identity differs')
    if sha(evidence/'parent-descriptor.json')!=prepare.PARENT or sha(evidence/'parent-liblagom-web.a')!=prepare.WEB:raise ValueError('parent identity differs')
    parent=json.loads((evidence/'parent-descriptor.json').read_text());validate_rows(parent['inputs'],value['inputs'])
    for row in parent['evidence']:
        relative=Path(row['name'])
        if relative.parts[0]!='evidence' or '..' in relative.parts:raise ValueError('parent evidence path differs')
        if sha(evidence/'parent-evidence'/Path(*relative.parts[1:]))!=row['sha256']:raise ValueError('parent evidence changed')
    capacity=prepare.capacity_module();before=capacity.archive_members(evidence/'parent-liblagom-web.a');after=capacity.archive_members(candidate/'liblagom-web.a')
    proofs={component:authenticate(component,evidence/component) for component in prepare.COMPONENTS}
    validate_members(before,after,{p['member']:p['object_sha256'] for p in proofs.values()})
    replacement=json.loads((evidence/'replacement-manifest.json').read_text())
    if replacement['before']!=before or replacement['after']!=after or replacement['compiled']!=proofs:raise ValueError('replacement audit differs')
    return value


def freeze(candidate,expected,output):
    def cache_json(path, value): input_cache.write(path, json.dumps(value, indent=2)+'\n')
    value=verify(candidate,expected)
    if output.is_relative_to(candidate):raise ValueError('new separate freeze output required')
    input_cache.prepare(output)
    for row in value['inputs']:input_cache.copy(candidate/row['name'],output/row['name'])
    cache_json(output/'inputs-manifest.json',value['inputs'])
    input_cache.write(output/'link-inputs.txt', ''.join(row['name']+'\n' for row in value['inputs'] if row['kind']!='resources'))
    input_cache.tree(candidate/'evidence',output/'x86-presentation-evidence')
    input_cache.copy(candidate/'descriptor.json',output/'x86-presentation-descriptor.json')
    cache_json(output/'provenance.json',{'schema':1,'architecture':'x86_64','candidate_sha256':expected,'accepted':False,'parent_descriptor_sha256':prepare.PARENT,'native_surface_abi':False})
    readonly(output)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='action',required=True)
    stage=sub.add_parser('build')
    for name in ('sdk','parent','renderer','document','output'):stage.add_argument(name,type=Path)
    stage.add_argument('identity')
    for action in ('verify','freeze'):
        stage=sub.add_parser(action);stage.add_argument('candidate',type=Path);stage.add_argument('expected')
        if action=='freeze':stage.add_argument('output',type=Path)
    args=parser.parse_args()
    if args.action=='build':build(*(getattr(args,name).resolve() for name in ('sdk','parent','renderer','document','output')),args.identity)
    elif args.action=='verify':verify(args.candidate.resolve(),args.expected)
    else:freeze(args.candidate.resolve(),args.expected,args.output.resolve())
