#!/usr/bin/env python3
"""Authenticate copied frontend or initial Library files and emit owned tables.

No network, dependency install, frontend build or guest execution occurs here.
The manifest is an explicit input, never a discovered substitute for a pin.
"""
import argparse,hashlib,json,os,stat
from pathlib import Path

VERSION=1
def digest(data):return hashlib.sha256(data).hexdigest()
def closed_object(pairs):
    result={}
    for key,value in pairs:
        if key in result:raise ValueError('duplicate manifest key')
        result[key]=value
    return result
def regular(path):
    if not stat.S_ISREG(path.lstat().st_mode):raise ValueError(f'regular file required: {path}')
def inventory(root,*,library=False):
    if not stat.S_ISDIR(root.lstat().st_mode):raise ValueError('regular asset directory required')
    result={}
    for directory,dirs,files in os.walk(root,followlinks=False):
        for name in dirs:
            if not stat.S_ISDIR((Path(directory)/name).lstat().st_mode):raise ValueError('symlink/special asset directory')
        for name in files:
            path=Path(directory)/name;regular(path);relative=path.relative_to(root).as_posix()
            if any(ord(c)<32 or c in '\\?#%' for c in relative):raise ValueError('unsupported asset path')
            result[relative]=path
    if not library and 'index.html' not in result:raise ValueError('frontend index.html required')
    return dict(sorted(result.items()))
def freeze(root,manifest,*,library=False):
    files=inventory(root,library=library)
    document={'version':VERSION,'files':{name:digest(path.read_bytes()) for name,path in files.items()}}
    with manifest.open('x') as output:output.write(json.dumps(document,sort_keys=True,indent=2)+'\n')
    return digest(manifest.read_bytes())
def authenticate(root,manifest,expected,*,library=False):
    if len(expected)!=64 or any(c not in '0123456789abcdef' for c in expected):raise ValueError('explicit lowercase SHA256 required')
    regular(manifest);raw=manifest.read_bytes()
    if digest(raw)!=expected:raise ValueError('frontend manifest hash mismatch')
    document=json.loads(raw,object_pairs_hook=closed_object)
    if set(document)!={'version','files'} or type(document['version']) is not int or document['version']!=VERSION or not isinstance(document['files'],dict):raise ValueError('closed frontend manifest required')
    files=inventory(root,library=library)
    if files.keys()!=document['files'].keys():raise ValueError('frontend exact file set mismatch')
    result={}
    for name,path in files.items():
        data=path.read_bytes()
        if digest(data)!=document['files'][name]:raise ValueError(f'frontend asset hash mismatch: {name}')
        result[name]=data
    return result
def mime(name):
    suffix=Path(name).suffix.lower()
    return {'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.json':'application/json','.svg':'image/svg+xml','.png':'image/png','.jpg':'image/jpeg','.jpeg':'image/jpeg','.ico':'image/x-icon','.woff2':'font/woff2','.woff':'font/woff','.wasm':'application/wasm'}.get(suffix,'application/octet-stream')
def emit(root,manifest,expected,output,*,library=False):
    files=authenticate(root,manifest,expected,library=library)
    destination=output.parent/f'derp-{"library" if library else "assets"}-{expected}';destination.mkdir(exist_ok=True)
    if not stat.S_ISDIR(destination.lstat().st_mode):raise ValueError('regular generated directory required')
    if output.exists() or output.is_symlink():regular(output)
    rows=[]
    for index,(name,data) in enumerate(files.items()):
        # Compile only these authenticated owned copies, never mutable inputs.
        copy=destination/f'{index:06d}.bin'
        if copy.exists():
            regular(copy)
            if copy.read_bytes()!=data:raise ValueError('generated asset copy differs')
        else:
            with copy.open('xb') as stream:stream.write(data)
        rows.append(f'({json.dumps("/"+name,ensure_ascii=False)},'+('' if library else json.dumps(mime(name))+',')+f'include_bytes!({json.dumps(str(copy.absolute()),ensure_ascii=False)})),')
    output.write_text('// Authenticated resources; generated in OUT_DIR.\n'
        +f'pub const MANIFEST_SHA256:&str="{expected}";\n'
        +('pub const FILES:&[(&str,&[u8])]=&[\n' if library else 'pub const ASSETS:&[(&str,&str,&[u8])]=&[\n')+'\n'.join(rows)+'\n];\n')
    return {'manifest_sha256':expected,'files':len(files),'bytes':sum(map(len,files.values()))}
def main():
    parser=argparse.ArgumentParser();sub=parser.add_subparsers(dest='command',required=True)
    prepare=sub.add_parser('freeze');prepare.add_argument('root',type=Path);prepare.add_argument('manifest',type=Path);prepare.add_argument('--library',action='store_true')
    build=sub.add_parser('emit');build.add_argument('root',type=Path);build.add_argument('manifest',type=Path);build.add_argument('sha256');build.add_argument('output',type=Path);build.add_argument('--library',action='store_true')
    args=parser.parse_args()
    if args.command=='freeze':print(freeze(args.root,args.manifest,library=args.library))
    else:print(json.dumps(emit(args.root,args.manifest,args.sha256,args.output,library=args.library),sort_keys=True))
if __name__=='__main__':main()
