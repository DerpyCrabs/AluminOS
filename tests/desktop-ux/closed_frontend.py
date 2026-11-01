#!/usr/bin/env python3
"""Admit an authenticated compiled client into a fresh ordinary UX fixture.

No server, build or guest starts here. The only added served file is the
existing standalone browser document; native API compatibility is a separate
source/compiled-graph gate, never inferred from file count.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import stat
import flow


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def inventory(root):
    root=Path(root)
    if root.is_symlink() or not root.is_dir():raise ValueError('regular asset root required')
    result={}
    for path in sorted(root.rglob('*')):
        mode=path.lstat().st_mode
        if stat.S_ISLNK(mode) or not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
            raise ValueError('nonregular asset rejected')
        if stat.S_ISREG(mode):result[path.relative_to(root).as_posix()]=digest(path)
    return result


def admit(frontend,provenance,expected_sha256,expected_count):
    provenance=Path(provenance)
    if provenance.is_symlink() or not provenance.is_file() or digest(provenance)!=expected_sha256:
        raise ValueError('provenance hash differs')
    record=json.loads(provenance.read_text());source=record.get('assets')
    if not isinstance(source,dict) or len(source)!=expected_count or expected_count<=0:
        raise ValueError('closed asset count differs')
    expected={}
    for name,value in source.items():
        if not isinstance(name,str) or not name.startswith('dist/client/'):
            raise ValueError('asset prefix differs')
        relative=name[len('dist/client/'):]
        if not relative or '\\' in relative or str(PurePosixPath(relative))!=relative or any(p in ('','.', '..') for p in relative.split('/')) or relative.startswith('/'):
            raise ValueError('noncanonical asset path')
        if not isinstance(value,str) or len(value)!=64 or any(c not in '0123456789abcdef' for c in value):
            raise ValueError('invalid asset digest')
        expected[relative]=value
    if 'index.html' not in expected or 'assets/desktop-ux.html' in expected:
        raise ValueError('missing entry or standalone collision')
    actual=inventory(frontend)
    if actual!=expected:raise ValueError('closed asset bytes/set differ')
    return expected


def prepare(backend,frontend,provenance,expected_sha256,expected_count,output,port):
    expected=admit(frontend,provenance,expected_sha256,expected_count)
    record=flow.prepare_backend(backend,frontend,output,port)
    served=expected|{'assets/desktop-ux.html':record['standalone_browser']}
    if record['frontend']!=expected or inventory(Path(output)/'dist/client')!=served:
        raise ValueError('prepared served assets differ')
    receipt={'provenance_sha256':expected_sha256,'compiled_asset_count':len(expected),
             'served_asset_count':len(served),'served_assets':served,
             'fixture_inputs_sha256':digest(Path(output)/'inputs.json'),
             'native_abi_accepted':False,'runtime_accepted':False,'guest_started':False}
    (Path(output)/'closed-frontend.json').write_text(json.dumps(receipt,indent=2,sort_keys=True)+'\n')
    return receipt


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('backend','frontend','provenance','output'):p.add_argument('--'+name,type=Path,required=True)
    p.add_argument('--provenance-sha256',required=True);p.add_argument('--asset-count',type=int,required=True);p.add_argument('--port',type=int,required=True)
    a=p.parse_args();print(json.dumps(prepare(a.backend,a.frontend,a.provenance,a.provenance_sha256,a.asset_count,a.output,a.port),indent=2))
