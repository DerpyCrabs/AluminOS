"""Occurrence-preserving archive operations for the four-member focus repair.

No candidate publication entry point. Parent admission is read-only; rebuilds
write a fresh external archive and verify every payload/name/occurrence.
"""
import hashlib,json,os,struct,subprocess
from pathlib import Path
PARENT='099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d'
AR='facf5c7b3ec9d3d7da68c75901e1bf70a22ce7293263623394caff366d284b59'
TARGETS={295:('Document.cpp.o','a3ae89c9983d1de13c3d46d534d1e83d95e15fd1cdfb29e5da5c3a61f6f0df2c'),318:('Node.cpp.o','23abc29eabd22e3669b58c14b002ffbf38c1cde5af97e462d33e5099f3cc7afb'),479:('Focus.cpp.o','b0d449e37ec73a08670a55497009af7952d3c6242ff7a991dec375823eaadd74'),498:('HTMLDialogElement.cpp.o','ed6d95333e183b25fedefebd419949e3c294f94be06e87ceb62fac5c37b7ad49')}
LAYOUT=(735,'be9ec925ee501d0c509b249743ee0b155bcf0ce088532f3f72ddffe9e1f3e9ec')
OBJECTS={295:'aea410ed1fb402acebb8d19ccdb5d01d9249eb50b9ee202fffa4a0e31560512d',318:'8cafb481cb4f078aea62f8bb402b0d26725cd5d786444441462a7aa03548db1d',479:'ef79f455969ce396cbd2702cdb659f79f3aae1fe4f273557f3acd0098908b526',498:'4f430384ecafdbd0551a0aaa245f750b09fe608b9aef254427aada4c4afc2bc6'}
def digest(data):return hashlib.sha256(data).hexdigest()
def sha(path):return digest(path.read_bytes())
def read(path):
 # GNU ar reader follows native-capacity/package.py; retain duplicate positions.
 data=path.read_bytes()
 if data[:8]!=b'!<arch>\n':raise ValueError('regular GNU archive required')
 offset=8;long_names=b'';rows=[];symbols={}
 while offset<len(data):
  header=data[offset:offset+60]
  if len(header)!=60 or header[58:]!=b'`\n':raise ValueError('invalid archive header')
  size=int(header[48:58].strip());begin=offset+60;end=begin+size
  if size<0 or end>len(data):raise ValueError('invalid archive size')
  name=header[:16].decode('ascii').strip();body=data[begin:end]
  if name=='//':long_names=body
  elif name in ('/','/SYM64/'):
   width=8 if name=='/SYM64/'else 4;fmt='>Q'if width==8 else'>I';count=struct.unpack_from(fmt,body)[0];names=body[width*(count+1):].split(b'\0')
   if len(names)<count:raise ValueError('invalid symbol index')
   for i in range(count):symbols.setdefault(names[i].decode(),[]).append(struct.unpack_from(fmt,body,width*(i+1))[0])
  else:
   if name.startswith('/'):
    index=int(name[1:]);name=long_names[index:long_names.index(b'/\n',index)].decode()
   else:name=name.removesuffix('/')
   if Path(name).name!=name or name in ('','.','..'):raise ValueError('flat safe member required')
   rows.append({'name':name,'sha256':digest(body),'data':body,'offset':offset})
  offset=end+(size&1)
 if offset!=len(data):raise ValueError('archive alignment differs')
 return rows,symbols
def defined_symbols(data):
 if data[:6]!=b'\x7fELF\x02\x01'or struct.unpack_from('<HH',data,16)!=(1,183):raise ValueError('ARM64 relocatable required')
 shoff=struct.unpack_from('<Q',data,40)[0];width,count=struct.unpack_from('<HH',data,58)
 if width!=64 or not count:raise ValueError('normal ELF sections required')
 sections=[struct.unpack_from('<IIQQQQIIQQ',data,shoff+i*width)for i in range(count)];names=set()
 for section in sections:
  if section[1]!=2:continue
  strings=sections[section[6]];table=data[strings[4]:strings[4]+strings[5]]
  for offset in range(section[4],section[4]+section[5],section[9]):
   name,info,other,index,value,size=struct.unpack_from('<IBBHQQ',data,offset)
   if index:names.add(table[name:table.index(b'\0',name)].decode())
 return names
def admit_parent(parent):
 descriptor=parent/'descriptor.json';library=parent/'liblagom-web.a'
 if parent.is_symlink()or descriptor.is_symlink()or library.is_symlink()or sha(descriptor)!=PARENT:raise ValueError('pinned regular099 parent required')
 row=next(r for r in json.loads(descriptor.read_text())['archives']if r['name']==library.name)
 if sha(library)!=row['sha256']:raise ValueError('parent archive changed')
 rows,index=read(library)
 for position,(name,old)in TARGETS.items():
  if rows[position]['name']!=name or rows[position]['sha256']!=old:raise ValueError('target occurrence changed')
 if rows[LAYOUT[0]]['name']!='Node.cpp.o'or rows[LAYOUT[0]]['sha256']!=LAYOUT[1]:raise ValueError('Layout duplicate changed')
 if '_ZN3Web3DOM4Node6removeEb'not in defined_symbols(rows[318]['data']):raise ValueError('DOM occurrence not identified')
 if not any(n.startswith('_ZN3Web6Layout4NodeC')for n in defined_symbols(rows[LAYOUT[0]]['data'])):raise ValueError('Layout occurrence not identified')
 return rows
def admit_repair(replacements):
 if set(replacements)!=set(OBJECTS):raise ValueError('exact four repair objects required')
 for position,payload in replacements.items():
  if digest(payload)!=OBJECTS[position]:raise ValueError('unreviewed repair object')
  defined_symbols(payload)
 if '_ZN3Web3DOM4Node6removeEb'not in defined_symbols(replacements[318]):raise ValueError('DOM repair not identified')
def validate_delta(before,after,replacements):
 if len(before)!=len(after)or [r['name']for r in before]!=[r['name']for r in after]:raise ValueError('member occurrence order changed')
 if set(replacements)-set(range(len(before))):raise ValueError('replacement occurrence absent')
 for i,(old,new)in enumerate(zip(before,after)):
  expected=digest(replacements[i])if i in replacements else old['sha256']
  if new['sha256']!=expected:raise ValueError('unexpected member payload change')
def rebuild(rows,replacements,tool,sdk,output):
 output=output.absolute()
 if os.uname().machine!='aarch64'or output.resolve()!=output or output.exists()or output.is_relative_to(sdk.resolve()):raise ValueError('fresh external ARM archive output required')
 if sha(tool)!=AR:raise ValueError('pinned llvm-ar required')
 if set(replacements)-set(range(len(rows))):raise ValueError('replacement occurrence absent')
 output.mkdir(parents=True);paths=[]
 for i,row in enumerate(rows):
  if Path(row['name']).name!=row['name']or row['name']in ('','.','..'):raise ValueError('safe member name required')
  path=output/'members'/str(i)/row['name'];path.parent.mkdir(parents=True);path.write_bytes(replacements.get(i,row['data']));paths.append(path)
 library=output/'libfocus.a';command=[str(tool),'qcsD',str(library),*map(str,paths)];(output/'command.json').write_text(json.dumps(command,indent=2)+'\n')
 with(output/'archive.log').open('wb')as log:run=subprocess.run(command,env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')},stdout=log,stderr=subprocess.STDOUT)
 if run.returncode:raise ValueError('archive rebuild failed; retained')
 after,index=read(library);validate_delta(rows,after,replacements)
 return library,after,index
