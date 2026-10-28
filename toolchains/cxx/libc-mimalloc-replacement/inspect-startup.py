#!/usr/bin/env python3
"""Read-only final native ELF callback evidence; run on Spark."""
import pathlib,subprocess,struct,json,hashlib,sys
p=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2]);assert not out.exists()
sections=subprocess.check_output(['readelf','-SW',str(p)],text=True)
syms=subprocess.check_output(['nm','-n','-C',str(p)],text=True)
by_address={}
for line in syms.splitlines():
 a=line.split(maxsplit=2)
 if len(a)==3:
  try:by_address.setdefault(int(a[0],16),[]).append(a[2])
  except ValueError:pass
records={}
with p.open('rb') as f:
 for name in ('.preinit_array','.init_array'):
  line=next(l for l in sections.splitlines() if ' '+name+' ' in l);fields=line.split();i=fields.index(name)
  offset=int(fields[i+3],16);size=int(fields[i+4],16);assert size%8==0
  f.seek(offset);data=f.read(size)
  records[name]=[dict(index=n,address=hex(a),symbols=by_address.get(a,[])) for n,(a,) in enumerate(struct.iter_unpack('<Q',data))]
out.write_text(json.dumps(dict(elf=str(p),elf_sha256=hashlib.sha256(p.read_bytes()).hexdigest(),callbacks=records),indent=2)+'\n')
print({k:len(v) for k,v in records.items()});print(records['.init_array'][:8])
