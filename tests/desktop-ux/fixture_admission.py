#!/usr/bin/env python3
"""Host-only closed fixture admission. No service, build, input or guest runs.

Immutable executable/assets and fresh mutable library/state have different
permission contracts. Receipts live outside the fixture and are rechecked,
including ownership/modes and effective access, immediately before launch.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import stat
from urllib.parse import urlsplit

EDITABLE=['Source','CopyTarget','MoveTarget','arm-notes.txt']


def sha(path):
    with Path(path).open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()


def save(path,value):
    with Path(path).open('x') as output:output.write(json.dumps(value,sort_keys=True,indent=2)+'\n')


def canonical(name):
    if not isinstance(name,str) or not name or name.startswith('/') or '\\' in name or str(PurePosixPath(name))!=name or any(p in ('','.', '..') for p in name.split('/')):
        raise ValueError('noncanonical fixture path')
    return name


def owned_path(path,owned_root):
    path=Path(path);owned_root=Path(owned_root)
    if not path.is_absolute() or path.resolve()!=path or not path.is_relative_to(owned_root) or path==owned_root:
        raise ValueError('real absolute owned fixture path required')
    return path


def tree(root,uid,gid):
    root=Path(root);result={}
    def record(path):
        info=path.lstat()
        if not (stat.S_ISREG(info.st_mode) or stat.S_ISDIR(info.st_mode)):
            raise ValueError('regular file/directory required; links rejected')
        if info.st_uid!=uid or info.st_gid!=gid:raise ValueError('foreign fixture UID/GID')
        name='.' if path==root else path.relative_to(root).as_posix()
        result[name]={'kind':'directory' if stat.S_ISDIR(info.st_mode) else 'file',
                      'uid':info.st_uid,'gid':info.st_gid,'mode':stat.S_IMODE(info.st_mode),
                      'links':info.st_nlink,'device':info.st_dev,'inode':info.st_ino}
    record(root)
    if result['.']['kind']!='directory':raise ValueError('fixture root directory required')
    for base,dirs,files in os.walk(root,followlinks=False):
        for name in sorted(dirs+files):record(Path(base)/name)
    return result


def directories(files):
    result={'.','state','library','dist','dist/client'}
    for name in files:
        canonical(name)
        result.update(str(p) for p in PurePosixPath(name).parents if str(p)!='.')
    return result


def mutable(name):return name=='state' or name.startswith('state/') or name=='library' or name.startswith('library/')


def audit(root,expected,uid,gid):
    if (uid,gid)!=(os.geteuid(),os.getegid()):raise ValueError('effective fixture owner differs')
    rows=tree(root,uid,gid);dirs=directories(expected)
    if {name for name,row in rows.items() if row['kind']=='file'}!=set(expected) or {name for name,row in rows.items() if row['kind']=='directory'}!=dirs:
        raise ValueError('closed fixture paths differ')
    for name,row in rows.items():
        path=Path(root) if name=='.' else Path(root)/name
        directory=row['kind']=='directory';writable=mutable(name)
        mode=(0o700 if writable else 0o500) if directory else (0o600 if writable else 0o500 if name=='backend' else 0o400)
        if row['mode']!=mode:raise ValueError('fixture mode differs: '+name)
        if writable and not directory and row['links']!=1:raise ValueError('hardlinked mutable payload rejected')
        flags=os.R_OK|(os.X_OK if directory or name=='backend' else 0)|(os.W_OK if writable else 0)
        if not os.access(path,flags,effective_ids=True) or (not writable and os.access(path,os.W_OK,effective_ids=True)):
            raise ValueError('effective fixture read/write/traverse differs: '+name)
        if not directory:
            if sha(path)!=expected[name]:raise ValueError('fixture bytes differ: '+name)
            row['sha256']=expected[name]
    return rows


def create(source,output,receipt,owned_root,inputs_pin,closed_pin):
    source=owned_path(source,owned_root);output=owned_path(output,owned_root);receipt=owned_path(receipt,owned_root)
    if output.exists() or receipt.exists() or receipt.is_relative_to(output) or output.is_relative_to(source):
        raise ValueError('fresh separate fixture/receipt required; never repair')
    uid,gid=os.geteuid(),os.getegid();source_rows=tree(source,uid,gid)
    if sha(source/'inputs.json')!=inputs_pin or sha(source/'closed-frontend.json')!=closed_pin:
        raise ValueError('source fixture pin differs')
    inputs=json.loads((source/'inputs.json').read_text());closed=json.loads((source/'closed-frontend.json').read_text())
    served=inputs['frontend']|{'assets/desktop-ux.html':inputs['standalone_browser']}
    if closed['fixture_inputs_sha256']!=inputs_pin or closed['served_assets']!=served:raise ValueError('source closed client receipt differs')
    files={'backend':inputs['backend']['sha256'],'inputs.json':inputs_pin,'closed-frontend.json':closed_pin,'config.json':sha(source/'config.json')}
    files.update({'dist/client/'+canonical(n):v for n,v in served.items()})
    files.update({'library/'+canonical(n):v for n,v in inputs['library'].items()})
    source_dirs=directories(files)-{'state'}
    if set(source_rows)!=set(files)|source_dirs:raise ValueError('source fixture paths differ or state already exists')
    for name,value in files.items():
        if source_rows[name]['kind']!='file' or sha(source/name)!=value:raise ValueError('source fixture bytes differ')
        if mutable(name) and source_rows[name]['links']!=1:raise ValueError('hardlinked mutable donor rejected')
    config=json.loads((source/'config.json').read_text());port=urlsplit(inputs['origin']).port
    expected_config={'port':port,'mediaDirs':[{'path':str(source/'library'),'name':'Media','editableFolders':EDITABLE}],'dataPath':str(source/'state')}
    if config!=expected_config:raise ValueError('source editable/state config differs')
    if not all(name in inputs['library'] for name in ('arm-notes.txt','Source/payload.txt','CopyTarget/keep.txt','MoveTarget/keep.txt')):
        raise ValueError('declared editable inputs missing')
    output.mkdir()
    for name in sorted(directories(files)-{'.'},key=lambda n:(n.count('/'),n)):(output/name).mkdir(exist_ok=True)
    for name in files:
        if name not in ('config.json','inputs.json','closed-frontend.json'):shutil.copyfile(source/name,output/name)
    config['mediaDirs'][0]['path']=str(output/'library');config['dataPath']=str(output/'state');save(output/'config.json',config)
    inputs.update(cwd=str(output),command=[str(output/'backend'),'--production','--config-path',str(output/'config.json')]);save(output/'inputs.json',inputs)
    closed['fixture_inputs_sha256']=sha(output/'inputs.json');save(output/'closed-frontend.json',closed)
    for name in files:
        path=output/name;path.chmod(0o600 if mutable(name) else 0o500 if name=='backend' else 0o400)
    for name in sorted(directories(files),key=lambda n:n.count('/'),reverse=True):
        (output if name=='.' else output/name).chmod(0o700 if mutable(name) else 0o500)
    expected={name:sha(output/name) for name in files};rows=audit(output,expected,uid,gid)
    result={'schema':1,'fixture':str(output),'uid':uid,'gid':gid,'files':expected,'paths':rows,
            'editable':EDITABLE,'state_initially_empty':True,'backend_origin':inputs['origin'],
            'source_fixture':str(source),'source_inputs_sha256':inputs_pin,'source_closed_sha256':closed_pin,
            'helper_sha256':sha(__file__),'guest':False,'runtime_accepted':False}
    save(receipt,result);return result


def verify(receipt,expected_receipt_sha256,owned_root):
    receipt=owned_path(receipt,owned_root)
    if not stat.S_ISREG(receipt.lstat().st_mode) or sha(receipt)!=expected_receipt_sha256:raise ValueError('fixture receipt pin differs')
    record=json.loads(receipt.read_text());root=owned_path(record['fixture'],owned_root)
    if record['helper_sha256']!=sha(__file__) or record['editable']!=EDITABLE:raise ValueError('fixture helper/declaration differs')
    actual=audit(root,record['files'],record['uid'],record['gid'])
    if actual!=record['paths']:raise ValueError('fixture ownership/mode/identity changed')
    return {'admitted':True,'fixture':str(root),'receipt_sha256':expected_receipt_sha256,'paths':len(actual),'guest_started':False}


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);sub=p.add_subparsers(dest='action',required=True)
    c=sub.add_parser('create')
    for name in ('source','output','receipt','owned-root'):c.add_argument('--'+name,type=Path,required=True)
    for name in ('inputs-pin','closed-pin'):c.add_argument('--'+name,required=True)
    v=sub.add_parser('verify')
    for name in ('receipt','owned-root'):v.add_argument('--'+name,type=Path,required=True)
    v.add_argument('--receipt-sha256',required=True)
    a=p.parse_args()
    result=create(a.source,a.output,a.receipt,a.owned_root,a.inputs_pin,a.closed_pin) if a.action=='create' else verify(a.receipt,a.receipt_sha256,a.owned_root)
    print(json.dumps({key:result[key] for key in result if key not in ('files','paths')}))
