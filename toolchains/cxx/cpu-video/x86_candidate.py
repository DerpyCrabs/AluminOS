#!/usr/bin/env python3
"""Package/freeze the separately pinned x86 CPU presentation candidate."""
import argparse, hashlib, importlib.util, json, os, shutil, subprocess, sys
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache
sys.dont_write_bytecode = True
from prepare import COMPILER, SOURCE, transform, validate_target
from package import archive_members, ARCHIVE, MEMBER

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('x86_browser_inputs', ROOT/'toolchains/cxx/browser-inputs.py')
original = importlib.util.module_from_spec(spec); spec.loader.exec_module(original)
def sha(path): return hashlib.sha256(path.read_bytes()).hexdigest()
def identity(rows): return [{k:r[k] for k in ('name','kind','sha256')} for r in rows]
def base_identity(): return identity(original.inputs(original.ENTRY, original.BRIDGE)[0])
def validate_rows(base, rows):
    assert len(rows)==len(base) and len({r['name'] for r in rows})==len(rows)
    assert [(r['name'],r['kind']) for r in rows]==[(r['name'],r['kind']) for r in base]
    assert [a['name'] for a,b in zip(base,rows) if a!=b]==[ARCHIVE]
def authenticate(directory, rows):
    assert not any(p.is_symlink() for p in directory.rglob('*'))
    for row in rows:
        assert Path(row['name']).name==row['name'] and sha(directory/row['name'])==row['sha256']
def write(path, value): path.write_text(json.dumps(value,indent=2)+'\n')

def package(parent, compiled, output):
    base=base_identity()
    assert identity(json.loads((parent/'inputs-manifest.json').read_text()))==base
    authenticate(parent,base)
    record=json.loads((compiled/'compile.json').read_text())
    assert record['architecture']=='x86_64' and record['source_sha256']==SOURCE
    source=Path(record['source']);assert sha(source)==SOURCE
    assert (compiled/'ImmutableBitmap.cpp').read_text()==transform(source.read_text())
    assert sha(compiled/'ImmutableBitmap.cpp')==record['transformed_sha256']
    assert sha(compiled/'recipe/CPUPresentation.h')==record['header_sha256']==sha(Path(__file__).with_name('CPUPresentation.h'))
    validate_target(record['command'],'x86_64')
    compiler=Path(record['command'][0]);assert sha(compiler)==COMPILER==record['compiler_sha256']
    obj=(compiled/MEMBER).read_bytes();assert obj[:6]==b'\x7fELF\x02\x01' and obj[16:20]==b'\x01\0\x3e\0'
    assert sha(compiled/MEMBER)==record['object_sha256']
    assert not output.exists() and not output.is_relative_to(parent) and not output.is_relative_to(compiled)
    output.mkdir(parents=True)
    for row in base: shutil.copyfile(parent/row['name'],output/row['name'])
    before=archive_members(parent/ARCHIVE)
    assert sum(r['name']==MEMBER for r in before)==1
    subprocess.run([str(compiler.parent/'llvm-ar'),'rDs',str(output/ARCHIVE),str(compiled/MEMBER)],
        env=dict(os.environ,LD_LIBRARY_PATH=str(compiler.parents[2]/'aarch64-linux-gnu')),check=True)
    after=archive_members(output/ARCHIVE)
    assert [r['name'] for r in before]==[r['name'] for r in after]
    assert [a['name'] for a,b in zip(before,after) if a!=b]==[MEMBER]
    assert next(r['sha256'] for r in after if r['name']==MEMBER)==record['object_sha256']
    rows=[dict(r,sha256=sha(output/r['name'])) for r in base];validate_rows(base,rows)
    write(output/'descriptor.json',dict(schema=1,architecture='x86_64',accepted=False,compiler_sha256=COMPILER,
        base=base,inputs=rows,source_sha256=SOURCE,compile=record,members_before=before,members_after=after))
    print(sha(output/'descriptor.json'))

def freeze(candidate, expected, output):
    def cache_json(path, value): input_cache.write(path, json.dumps(value, indent=2)+'\n')
    assert sha(candidate/'descriptor.json')==expected
    descriptor=json.loads((candidate/'descriptor.json').read_text())
    assert descriptor['schema']==1 and descriptor['architecture']=='x86_64' and descriptor['accepted'] is False
    assert descriptor['compiler_sha256']==COMPILER and descriptor['source_sha256']==SOURCE
    base=base_identity();assert descriptor['base']==base
    rows=descriptor['inputs'];validate_rows(base,rows);authenticate(candidate,rows)
    input_cache.prepare(output)
    for row in rows:
        input_cache.copy(candidate/row['name'],output/row['name']);assert sha(output/row['name'])==row['sha256']
    cache_json(output/'inputs-manifest.json',rows)
    input_cache.write(output/'link-inputs.txt', ''.join(r['name']+'\n' for r in rows if r['kind']!='resources'))
    cache_json(output/'provenance.json',dict(schema=1,architecture='x86_64',candidate_sha256=expected,accepted=False))
    for path in output.iterdir():path.chmod(0o444)
    output.chmod(0o555)

if __name__=='__main__':
    p=argparse.ArgumentParser();sub=p.add_subparsers(dest='action',required=True)
    a=sub.add_parser('package');a.add_argument('parent',type=Path);a.add_argument('compiled',type=Path);a.add_argument('output',type=Path)
    a=sub.add_parser('freeze');a.add_argument('candidate',type=Path);a.add_argument('expected');a.add_argument('output',type=Path)
    args=p.parse_args()
    if args.action=='package':package(args.parent.resolve(strict=True),args.compiled.resolve(strict=True),args.output.resolve())
    else:freeze(args.candidate.resolve(strict=True),args.expected,args.output.resolve())
