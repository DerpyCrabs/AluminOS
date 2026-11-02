#!/usr/bin/env python3
"""Package/freeze only the authenticated x86 first-party adapter capacity delta."""
import argparse
import hashlib
import json
import os
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache
import shutil
import subprocess
import sys
sys.dont_write_bytecode = True
from prepare import COMPILER, DATABASE, ENTRY_COMMAND, LAYOUT, INTERACTION, ENTRY_HEADER, COMPATIBILITY, SOURCES, TRANSFORMS, authenticate, command_from_original, elf, inputs, sha, transform, validate_target, write

PARENT_ID = 'cpuvideo-x86-02'
PARENT = '3af58c3580281c193fd8ec82c014fc0d55ba4da42ea7b8c9b3028588e5f84022'
CHANGES = {'libaluminos-browser-entry.a': ('entry','entry.o'), 'liblagom-webview.a': ('nativeview','NativeView.cpp.o')}

def archive_members(path):
    """GNU ar payload identities, preserving duplicate-name occurrence order."""
    data=path.read_bytes();assert data[:8]==b'!<arch>\n'
    offset=8;long_names=b'';rows=[]
    while offset<len(data):
        header=data[offset:offset+60];assert len(header)==60 and header[58:]==b'`\n'
        size=int(header[48:58].strip());assert size>=0
        begin=offset+60;end=begin+size;assert end<=len(data)
        name=header[:16].decode('ascii').strip();body=data[begin:end]
        if name=='//':long_names=body
        elif name not in ('/','/SYM64/'):
            if name.startswith('/'):
                index=int(name[1:]);assert 0<=index<len(long_names)
                name=long_names[index:long_names.index(b'/\n',index)].decode('utf-8')
            else:name=name.removesuffix('/')
            assert Path(name).name==name and name not in ('','.','..')
            rows.append(dict(name=name,sha256=hashlib.sha256(body).hexdigest()))
        offset=end+(size&1)
    assert offset==len(data)
    return rows

def validate_members(before,after,member,expected):
    assert len(before)==len(after) and [r['name'] for r in before]==[r['name'] for r in after]
    assert sum(r['name']==member for r in before)==1
    assert [a['name'] for a,b in zip(before,after) if a!=b]==[member]
    assert next(r['sha256'] for r in after if r['name']==member)==expected

def validate_rows(base,rows):
    assert len(rows)==len(base) and len({r['name'] for r in rows})==len(rows)
    assert [(r['name'],r['kind']) for r in rows]==[(r['name'],r['kind']) for r in base]
    assert {a['name'] for a,b in zip(base,rows) if a!=b}==set(CHANGES)
    for row in rows:
        assert set(row)=={'name','kind','sha256'}
        assert row['kind'] in ('archive','object','resources')
        assert Path(row['name']).name==row['name'] and row['name'] not in ('','.','..')
        assert len(row['sha256'])==64 and all(c in '0123456789abcdef' for c in row['sha256'])

def authenticate_files(directory,rows):
    assert not directory.is_symlink() and not any(p.is_symlink() for p in directory.rglob('*'))
    for row in rows:
        assert Path(row['name']).name==row['name'] and sha(directory/row['name'])==row['sha256']

def parent_descriptor(path):
    assert sha(path)==PARENT
    value=json.loads(path.read_text())
    assert value['schema']==1 and value['architecture']=='x86_64' and value['accepted'] is False
    assert value['compiler_sha256']==COMPILER
    assert len(value['inputs'])==len(value['base'])
    return value

def readonly(directory):
    for path in directory.rglob('*'):
        if path.is_file():path.chmod(0o444)
    for path in sorted((p for p in directory.rglob('*') if p.is_dir()),reverse=True):path.chmod(0o555)
    directory.chmod(0o555)

def package(sdk,parent,nativeview,entry,output):
    descriptor=parent_descriptor(parent/'descriptor.json');base=descriptor['inputs']
    authenticate_files(parent,base)
    compiled={'nativeview':nativeview,'entry':entry}
    records={key:authenticate(sdk,key,path) for key,path in compiled.items()}
    assert not output.exists() and all(not output.is_relative_to(path) for path in (sdk,parent,nativeview,entry))
    output.mkdir(parents=True);evidence=output/'evidence';evidence.mkdir()
    for row in base:shutil.copyfile(parent/row['name'],output/row['name'])
    shutil.copyfile(parent/'descriptor.json',evidence/'parent-descriptor.json')
    compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
    env=dict(os.environ,LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    deltas={}
    for archive,(component,member) in CHANGES.items():
        before=archive_members(parent/archive)
        assert sum(r['name']==member for r in before)==1
        shutil.copyfile(parent/archive,evidence/('parent-'+archive))
        args=[str(compiler.with_name('llvm-ar')),'rDs',str(output/archive),str(compiled[component]/member)]
        subprocess.run(args,env=env,check=True)
        after=archive_members(output/archive)
        validate_members(before,after,member,records[component]['object_sha256'])
        deltas[archive]=dict(member=member,before=before,after=after,command=args)
        proof=evidence/component;proof.mkdir()
        for name,(path,_) in inputs(sdk,component).items():shutil.copyfile(path,proof/name)
        database=sdk/('build/x86_64-browser/compile_commands.json' if component=='nativeview' else 'build/x86_64-browser-interaction/compile-entry.command.json')
        shutil.copyfile(database,proof/'compiler-input.json')
        source=SOURCES[component][0]
        for name in (source,member,'command.json','provenance.json','compile.log'):
            shutil.copyfile(compiled[component]/name,proof/name)
    rows=[dict(row,sha256=sha(output/row['name'])) for row in base];validate_rows(base,rows)
    proof_rows=[dict(name=p.relative_to(output).as_posix(),sha256=sha(p)) for p in sorted(evidence.rglob('*')) if p.is_file()]
    result=dict(schema=1,architecture='x86_64',accepted=False,parent_descriptor=PARENT_ID,parent_descriptor_sha256=PARENT,
        compiler_sha256=COMPILER,base=base,inputs=rows,components=records,members=deltas,evidence=proof_rows,
        transformations={key:[list(pair) for pair in value] for key,value in TRANSFORMS.items()},
        implementation_wrapper=False,engine_algorithms_changed=False,
        recipe={p.name:sha(p) for p in sorted(Path(__file__).parent.iterdir()) if p.is_file()})
    write(output/'descriptor.json',result)
    verify(output,sha(output/'descriptor.json'))
    authenticate_files(parent,base)
    readonly(output)
    print(sha(output/'descriptor.json'))

def verify(candidate,expected):
    assert sha(candidate/'descriptor.json')==expected
    value=json.loads((candidate/'descriptor.json').read_text())
    assert value['schema']==1 and value['architecture']=='x86_64' and value['accepted'] is False
    assert value['parent_descriptor']==PARENT_ID and value['parent_descriptor_sha256']==PARENT
    assert value['compiler_sha256']==COMPILER and value['implementation_wrapper'] is False and value['engine_algorithms_changed'] is False
    assert value['transformations']=={key:[list(pair) for pair in data] for key,data in TRANSFORMS.items()}
    parent=parent_descriptor(candidate/'evidence/parent-descriptor.json')
    assert value['base']==parent['inputs'];validate_rows(value['base'],value['inputs'])
    authenticate_files(candidate,value['inputs'])
    names=set()
    for row in value['evidence']:
        name=Path(row['name']);assert not name.is_absolute() and '..' not in name.parts and name.parts[0]=='evidence'
        assert row['name'] not in names;names.add(row['name'])
        assert sha(candidate/name)==row['sha256']
    assert names=={p.relative_to(candidate).as_posix() for p in (candidate/'evidence').rglob('*') if p.is_file()}
    assert set(value['members'])==set(CHANGES) and set(value['components'])==set(SOURCES)
    for archive,(component,member) in CHANGES.items():
        record=value['components'][component];proof=candidate/'evidence'/component
        assert record['architecture']=='x86_64' and record['component']==component
        assert record['compiler_sha256']==COMPILER
        source,_,original,transformed=SOURCES[component]
        assert record['source']==source and record['member']==member
        assert record['original_source_sha256']==original and sha(proof/'original.cpp')==original
        assert record['source_sha256']==transformed and sha(proof/source)==transformed
        assert (proof/source).read_text()==transform(component,(proof/'original.cpp').read_text())
        assert sha(proof/member)==record['object_sha256'];elf((proof/member).read_bytes())
        assert sha(proof/'command.json')==record['command_sha256']
        assert json.loads((proof/'command.json').read_text())==record['command'];validate_target(record['command'])
        expected_headers={'NativeView.h':LAYOUT,'interaction-v1.h':INTERACTION}
        if component=='entry':expected_headers.update({'entry.h':ENTRY_HEADER,'compatibility.h':COMPATIBILITY})
        assert record['headers']==expected_headers
        for name,digest in expected_headers.items():assert sha(proof/name)==digest
        expected_database=DATABASE if component=='nativeview' else ENTRY_COMMAND
        assert record['database_sha256']==expected_database and sha(proof/'compiler-input.json')==expected_database
        original=json.loads((proof/'compiler-input.json').read_text())
        if component=='nativeview':
            matches=[r for r in original if r['file'].endswith('/AluminOSBrowser/NativeView.cpp')]
            assert len(matches)==1
            import shlex
            original=shlex.split(matches[0]['command'])
        args=record['command'];sdk=Path(args[0]).parents[5]
        assert args.count('-c')==args.count('-o')==1
        compiled_source=Path(args[args.index('-c')+1]);compiled_object=Path(args[args.index('-o')+1])
        assert compiled_source.name==source and compiled_object.name==member and compiled_source.parent==compiled_object.parent
        assert args==command_from_original(sdk,component,compiled_source,compiled_object,original)
        old=candidate/'evidence'/('parent-'+archive)
        assert sha(old)==next(r['sha256'] for r in value['base'] if r['name']==archive)
        before=archive_members(old);after=archive_members(candidate/archive)
        delta=value['members'][archive]
        assert delta['before']==before and delta['after']==after and delta['member']==member
        validate_members(before,after,member,record['object_sha256'])
    return value

def freeze(candidate,expected,output):
    def cache_json(path, value): input_cache.write(path, json.dumps(value, indent=2)+'\n')
    value=verify(candidate,expected)
    assert not output.is_relative_to(candidate)
    input_cache.prepare(output)
    for row in value['inputs']:
        input_cache.copy(candidate/row['name'],output/row['name']);assert sha(output/row['name'])==row['sha256']
    cache_json(output/'inputs-manifest.json',value['inputs'])
    input_cache.write(output/'link-inputs.txt', ''.join(r['name']+'\n' for r in value['inputs'] if r['kind']!='resources'))
    input_cache.tree(candidate/'evidence',output/'native-capacity-evidence')
    input_cache.copy(candidate/'descriptor.json',output/'native-capacity-descriptor.json')
    cache_json(output/'provenance.json',dict(schema=1,architecture='x86_64',candidate_sha256=expected,accepted=False,
        parent_descriptor=PARENT_ID,parent_descriptor_sha256=PARENT))
    readonly(output)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='action',required=True)
    p=sub.add_parser('package');p.add_argument('sdk',type=Path);p.add_argument('parent',type=Path);p.add_argument('nativeview',type=Path);p.add_argument('entry',type=Path);p.add_argument('output',type=Path)
    for action in ('verify','freeze'):
        p=sub.add_parser(action);p.add_argument('candidate',type=Path);p.add_argument('expected')
        if action=='freeze':p.add_argument('output',type=Path)
    args=parser.parse_args()
    if args.action=='package':package(*(getattr(args,k).resolve(strict=k!='output') for k in ('sdk','parent','nativeview','entry','output')))
    elif args.action=='freeze':freeze(args.candidate.resolve(strict=True),args.expected,args.output.resolve())
    else:verify(args.candidate.resolve(strict=True),args.expected)
