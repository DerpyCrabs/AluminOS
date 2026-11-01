"""One offline child of exact0cdf, replacing only Heap root-enumeration order."""
import argparse,hashlib,importlib.util,json,os,shutil,struct
from pathlib import Path
HERE=Path(__file__).resolve().parent
HELPER=HERE.parent/'modal-focus/archive.py'
HELPER_PIN='93572124a93c853d0dd938c7201c600e4b6c8fdd2b0a88f33ee160f3050f00da'
PARENT='0cdfaa87f122bd8c38582b778b7f95bd5af1885ed3ae5fc13ae374151d84179f'
TARGETS={8:('Heap.cpp.o','9dca762972512cac2a4abd7f3b6e2b4c5555d619da6572c40b251b933954a143')}
OBJECTS={8:'41aed58f77d62a143588e8c20542d660b389cf82695f9ed8ec3174e9e040da25'}
SOURCES={'Heap.cpp':'b924d1d74c6e2e136f6709352a0db4e5729253a272d963790f9213dfe3891b71'}
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p,d):p.write_text(json.dumps(d,indent=2)+'\n')
def row(p):return {'name':p.name,'sha256':sha(p),'bytes':p.stat().st_size}
def expected_index(rows):
 result={}
 for row in rows:
  data=row['data']
  if data[:6]!=b'\x7fELF\x02\x01'or struct.unpack_from('<HH',data,16)!=(1,183):raise ValueError('ARM relocatable member required')
  start=struct.unpack_from('<Q',data,40)[0];width,count=struct.unpack_from('<HH',data,58)
  if width!=64:raise ValueError('normal ELF section headers required')
  sections=[struct.unpack_from('<IIQQQQIIQQ',data,start+i*width)for i in range(count)]
  for section in sections:
   if section[1]!=2:continue
   strings=sections[section[6]];table=data[strings[4]:strings[4]+strings[5]]
   for offset in range(section[4],section[4]+section[5],section[9]):
    name,info,_,index,_,_=struct.unpack_from('<IBBHQQ',data,offset)
    if name and index and info>>4 in (1,2,10):result.setdefault(table[name:table.index(b'\0',name)].decode(),[]).append(row['offset'])
 return result

def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('parent',type=Path);p.add_argument('shadow',type=Path);p.add_argument('sdk',type=Path);p.add_argument('ar',type=Path);p.add_argument('output',type=Path);a=p.parse_args();parent=a.parent.resolve();shadow=a.shadow.resolve();sdk=a.sdk.resolve();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not any(n in out.parts for n in ['target','artifacts'])or any(out.is_relative_to(x)for x in [parent,shadow,sdk]):raise ValueError('fresh external ARM offline output required')
 if sha(HELPER)!=HELPER_PIN or sha(parent/'descriptor.json')!=PARENT:raise ValueError('exact occurrence helper and parser0cdf parent required')
 spec=importlib.util.spec_from_file_location('gc_occurrence_archive',HELPER);archive=importlib.util.module_from_spec(spec);spec.loader.exec_module(archive);descriptor=json.loads((parent/'descriptor.json').read_text());members,_=archive.read(parent/'liblagom-gc.a');web,_=archive.read(parent/'liblagom-web.a');
 if len(members)!=12 or len(web)!=2139:raise ValueError('closed GC/Web member inventories required')
 native=descriptor['archives']+[descriptor['bridge'],descriptor['resources']];inputs=native+descriptor['evidence']
 if len(native)!=78 or len({r['name']for r in inputs})!=len(inputs):raise ValueError('closed native099 leaf set required')
 for r in inputs:
  path=parent/r['name']
  if Path(r['name']).name!=r['name']or path.is_symlink()or not path.is_file()or sha(path)!=r['sha256']:raise ValueError('parent leaf changed')
 for name,pin in SOURCES.items():
  if sha(shadow/'source/Libraries/LibGC'/name)!=pin:raise ValueError('Heap source changed')
 replacements={}
 for pos,(name,pin)in TARGETS.items():
  if members[pos]['name']!=name or members[pos]['sha256']!=pin:raise ValueError('Heap target occurrence changed')
  path=shadow/name
  if path.is_symlink()or sha(path)!=OBJECTS[pos]:raise ValueError('Heap object changed')
  replacements[pos]=path.read_bytes();archive.defined_symbols(replacements[pos])
 if sha(a.ar)!=archive.AR:raise ValueError('pinned occurrence-aware archive tool required')
 out.mkdir(parents=True);candidate=out/'candidate';candidate.mkdir();(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'archive.py').write_bytes(HELPER.read_bytes())
 for r in inputs:shutil.copyfile(parent/r['name'],candidate/r['name'])
 library,after,index=archive.rebuild(members,replacements,a.ar,sdk,out/'rebuild');symbols=[n for n in archive.defined_symbols(replacements[8])if n.startswith('_ZN2GC4Heap')and 'gather_roots'in n]
 if len(symbols)!=1 or index.get(symbols[0])!=[after[8]['offset']]:raise ValueError('unique Heap root-gathering symbol required')
 symbol=symbols[0]
 # All duplicate members keep their exact occurrence, order, payload and namespace.
 archive.validate_delta(members,after,replacements)
 if index!=expected_index(after):raise ValueError('complete archive symbol index differs from ELF definitions')
 shutil.copyfile(library,candidate/'liblagom-gc.a');unchanged=[r['name']for r in native if r['name']!='liblagom-gc.a']
 if len(unchanged)!=77 or any(sha(candidate/n)!=next(r['sha256']for r in native if r['name']==n)for n in unchanged):raise ValueError('unrelated native leaf changed')
 shutil.copyfile(parent/'descriptor.json',candidate/'gc-parent-descriptor.json');shutil.copyfile(parent/'audit-summary.json',candidate/'gc-parent-audit.json');manifest=json.loads((candidate/'archive-manifest.json').read_text());manifest['directory']=str(candidate)
 for r in manifest['archives']:r.update(source=str(candidate/r['name']),sha256=sha(candidate/r['name']))
 write(candidate/'archive-manifest.json',manifest);audit=json.loads((candidate/'audit-summary.json').read_text());audit.update(complete=False,accepted=False);audit['provenance']['manifest_sha256']=sha(candidate/'archive-manifest.json');audit['uncovered'].append({'reason':'Collector enumeration self-root regression and ARM object only; no child guest qualification.'});write(candidate/'audit-summary.json',audit)
 identities=lambda rows:[{k:r[k]for k in ['name','sha256','offset']}for r in rows]
 proof={'parent_descriptor_sha256':PARENT,'before':identities(members),'after':identities(after),'replacements':{str(i):{'name':members[i]['name'],'old':members[i]['sha256'],'new':sha(shadow/members[i]['name'])}for i in replacements},'symbol_index':{symbol:8},'unchanged_native_leaves':unchanged,'recipe_sha256':sha(Path(__file__)),'archive_helper_sha256':HELPER_PIN,'accepted':False,'published':False,'guest_acceptance':False};write(candidate/'gc-enumeration.json',proof)
 descriptor.update(id='gc-enumeration0cdf-draft01',os_only=False,accepted=False,packager_sha256=sha(Path(__file__)));descriptor['archives']=[row(candidate/r['name'])for r in descriptor['archives']];names=[r['name']for r in descriptor['evidence']]+['gc-parent-descriptor.json','gc-parent-audit.json','gc-enumeration.json'];descriptor['evidence']=[row(candidate/n)for n in names];write(candidate/'descriptor.json',descriptor)
 for r in descriptor['archives']+descriptor['evidence']+[descriptor['bridge'],descriptor['resources']]:
  if sha(candidate/r['name'])!=r['sha256']:raise ValueError('draft closure changed')
 for path in candidate.iterdir():path.chmod(0o444)
 candidate.chmod(0o555);write(out/'result.json',{'candidate':str(candidate),'descriptor_sha256':sha(candidate/'descriptor.json'),'accepted':False,'published':False,'image_or_guest':False,'changed_occurrences':sorted(replacements),'members':len(after),'unchanged_web_members':len(web),'unchanged_native_leaves':77,'all_other_member_occurrences_unchanged':True,'symbol_index_correct':True});print((out/'result.json').read_text())
if __name__=='__main__':main()
