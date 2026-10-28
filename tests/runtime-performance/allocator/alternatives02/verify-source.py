import pathlib,tarfile,hashlib,json
p=pathlib.Path('/home/crab/Projects/AluminOS-allocator-alternatives02');old=pathlib.Path('/home/crab/Projects/allocator-alternatives.ml7KlK6w');result={}
for archive,base,pin in [(old/'mimalloc-v2.5.2.tar.gz',old,'72f6a8e721ff86528c74d390c0284734b306d0556527c0571d789d79ab8aa89d'),(p/'snmalloc-0.7.6.tar.gz',p,'66aaf04e41985e56c29c5919a4dcccde61eb7fd1495b08c1c0a6d2e1f9823094'),(p/'rpmalloc-2.0.1.tar.gz',p,'085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410')]:
 assert hashlib.sha256(archive.read_bytes()).hexdigest()==pin
 records={}
 with tarfile.open(archive) as t:
  for m in t.getmembers():
   if not m.isfile():continue
   content=t.extractfile(m).read();assert (base/m.name).read_bytes()==content,m.name
   records[m.name]=hashlib.sha256(content).hexdigest()
 result[archive.name]=dict(archive_sha256=pin,files=records)
print(json.dumps(dict(observation='post-run source identity check',sources=result),indent=2))
