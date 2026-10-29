#!/usr/bin/env python3
"""Fetch unmodified official WebKit published Speedometer2.0 assets on Spark3."""
import concurrent.futures,hashlib,json,re,socket,sys,time,urllib.request
from pathlib import Path,PurePosixPath
from urllib.parse import urlsplit
REVISION='67c14ad5dc159daa71b48d3a5a6d354edd87d7b2'
TREE='130bc122746cfd3e79aa4485fd02091ce281c4a6'
TREE_JSON_SHA256='8153a451ae2938943d379d2470b604ebe14d7a86964cee2526780f498486a00c'
PREFIX='Websites/browserbench.org/Speedometer2.0'
BASE=f'https://raw.githubusercontent.com/WebKit/WebKit/{REVISION}/{PREFIX}/'
def sha(data):return hashlib.sha256(data).hexdigest()
def add_shared(destination, data=None):
 path='Websites/browserbench.org/resources/statistics.js'
 if data is None:
  with urllib.request.urlopen(f'https://raw.githubusercontent.com/WebKit/WebKit/{REVISION}/{path}',timeout=30) as response:data=response.read()
 assert len(data)==8953
 assert hashlib.sha1(b'blob '+str(len(data)).encode()+b'\0'+data).hexdigest()=='6b795570fce56f3fd562592e202c4cb4674341f2'
 assert sha(data)=='7dea4fca2a81db14e9f432148b2fb740f476356c7032224f14596d4dca744bfa'
 shared=destination/'shared';shared.mkdir();(shared/'statistics.js').write_bytes(data)
 manifest=f'{sha(data)}  statistics.js\n'.encode();(destination/'shared-files.sha256').write_bytes(manifest)
 return dict(shared_manifest_sha256=sha(manifest),shared_resources=[dict(path=path,url='/resources/statistics.js',sha256=sha(data),bytes=len(data),git_blob='6b795570fce56f3fd562592e202c4cb4674341f2')])
def main():
 assert socket.gethostname().split('.')[0]=='spark-acb5','Spark3 only'
 tree_bytes=(Path(__file__).parent/'upstream-tree.json').read_bytes();assert sha(tree_bytes)==TREE_JSON_SHA256
 tree=json.loads(tree_bytes);assert tree['sha']==TREE and not tree['truncated']
 destination=Path(sys.argv[1]).resolve();destination.mkdir(parents=True,exist_ok=False)
 root=destination/'Speedometer2.0';root.mkdir()
 rows=[row for row in tree['tree'] if row['type']=='blob']
 def fetch(row):
  path=PurePosixPath(row['path']);assert not path.is_absolute() and '..' not in path.parts
  assert row['mode'] in ('100644','100755')
  for attempt in range(4):
   try:
    with urllib.request.urlopen(BASE+str(path),timeout=60) as response:data=response.read()
    break
   except Exception:
    if attempt==3:raise
    time.sleep(attempt+1)
  assert len(data)==row['size'],str(path)
  assert hashlib.sha1(b'blob '+str(len(data)).encode()+b'\0'+data).hexdigest()==row['sha'],str(path)
  output=root/str(path);output.parent.mkdir(parents=True,exist_ok=True);output.write_bytes(data)
  return str(path),sha(data)
 with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:files=dict(pool.map(fetch,rows))
 (destination/'files.sha256').write_text(''.join(f'{digest}  {name}\n' for name,digest in sorted(files.items())))
 tests=(root/'resources/tests.js').read_text();urls=re.findall(r"url: '([^']+)'",tests)
 for url in urls:
  path=root/'resources'/urlsplit(url).path
  if path.is_dir():path/= 'index.html'
  assert path.is_file(),url
 comparison={}
 for name in ('index.html','resources/main.js','resources/tests.js','resources/benchmark-runner.js'):
  with urllib.request.urlopen('https://browserbench.org/Speedometer2.0/'+name,timeout=60) as response:published=response.read()
  comparison[name]=dict(published_sha256=sha(published),pinned_sha256=files[name],identical=sha(published)==files[name])
 evidence=dict(version='2.0',upstream='https://github.com/WebKit/WebKit',revision=REVISION,source_path=PREFIX,tree=TREE,tree_json_sha256=TREE_JSON_SHA256,host=socket.gethostname(),root=str(root),index='index.html',files=len(files),bytes=sum(row['size'] for row in rows),file_manifest_sha256=sha((destination/'files.sha256').read_bytes()),suite_entries=urls,published_comparison=comparison,modifications=[],build='none: official published subtree includes generated workload assets',verification='all official Git blob identities and sizes; all17 suite entries; no browser run')
 evidence.update(add_shared(destination))
 (destination/'prepared.json').write_text(json.dumps(evidence,indent=2)+'\n')
 print(json.dumps(evidence,indent=2))
if __name__=='__main__':main()
