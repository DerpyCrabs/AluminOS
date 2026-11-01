"""One offline child of exact745, replacing only the abort-aware HTML parser."""
import argparse,hashlib,importlib.util,json,os,shutil,struct
from pathlib import Path
HERE=Path(__file__).resolve().parent
HELPER=HERE.parent/'modal-focus/archive.py'
HELPER_PIN='93572124a93c853d0dd938c7201c600e4b6c8fdd2b0a88f33ee160f3050f00da'
PARENT='745cf09858e838b50cc3e06350f5aa2c0b9113a97f24d099e8c6d09df37bde37'
TARGETS={598:('HTMLParser.cpp.o','fe9f87ce12afd071cd2106f696aff07225a5287408e30c2ef612081b24559fda')}
OBJECTS={598:'c5ed9abd7e5042b5c011d4835a2cd24a2e9f3d8b7cc6e6f55fc849b2666cb8e4'}
SOURCES={'HTML/Window.cpp':'c15aa377cd2e09584e2c2703bd06db236a96ee607492d8dbe797fa0c0f476c56','HTML/Window.h':'04c8b0271d27600941163707c5acb20950e92aae747b272f492483cfe7341d50','DOM/Document.cpp':'af31f0661f55261a05ab09c4d8c28aa85ddb20601ad2aa16ebffc577d44d3a89','HTML/Parser/HTMLParser.cpp':'bf891a8a3f57412b00e4dad1118f501496d9a8c483b3f817b7b6ba9c6d573fe5'}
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
 if sha(HELPER)!=HELPER_PIN or sha(parent/'descriptor.json')!=PARENT:raise ValueError('exact occurrence helper and join745 parent required')
 spec=importlib.util.spec_from_file_location('idle_occurrence_archive',HELPER);archive=importlib.util.module_from_spec(spec);spec.loader.exec_module(archive);descriptor=json.loads((parent/'descriptor.json').read_text());members,_=archive.read(parent/'liblagom-web.a');native=descriptor['archives']+[descriptor['bridge'],descriptor['resources']];inputs=native+descriptor['evidence']
 if len(native)!=78 or len({r['name']for r in inputs})!=len(inputs):raise ValueError('closed native099 leaf set required')
 for r in inputs:
  path=parent/r['name']
  if Path(r['name']).name!=r['name']or path.is_symlink()or not path.is_file()or sha(path)!=r['sha256']:raise ValueError('parent leaf changed')
 for name,pin in SOURCES.items():
  if sha(shadow/'source/Libraries/LibWeb'/name)!=pin:raise ValueError('composed parser source changed')
 replacements={}
 for pos,(name,pin)in TARGETS.items():
  if members[pos]['name']!=name or members[pos]['sha256']!=pin:raise ValueError('parser target occurrence changed')
  path=shadow/name
  if path.is_symlink()or sha(path)!=OBJECTS[pos]:raise ValueError('parser object changed')
  replacements[pos]=path.read_bytes();archive.defined_symbols(replacements[pos])
 if members[668]['name']!='Window.cpp.o'or members[668]['sha256']!='0ee1b3790865ea4fe0c78a261d9239b03994043fe50e9f8a11dabeeb1229c9e9':raise ValueError('inherited Window idle fix changed')
 if sha(a.ar)!=archive.AR:raise ValueError('pinned occurrence-aware archive tool required')
 out.mkdir(parents=True);candidate=out/'candidate';candidate.mkdir();(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'archive.py').write_bytes(HELPER.read_bytes())
 for r in inputs:shutil.copyfile(parent/r['name'],candidate/r['name'])
 library,after,index=archive.rebuild(members,replacements,a.ar,sdk,out/'rebuild');symbols=[n for n in archive.defined_symbols(replacements[598])if n.startswith('_ZN3Web4HTML10HTMLParser')and 'the_end'in n]
 if len(symbols)!=1 or index.get(symbols[0])!=[after[598]['offset']]:raise ValueError('unique parser completion symbol required')
 symbol=symbols[0]
 if after[668]['sha256']!=members[668]['sha256']:raise ValueError('Window parser object changed')
 # All duplicate members keep their exact occurrence, order, payload and namespace.
 archive.validate_delta(members,after,replacements)
 if index!=expected_index(after):raise ValueError('complete archive symbol index differs from ELF definitions')
 for pos in [318,735]:
  if after[pos]['name']!='Node.cpp.o'or after[pos]['sha256']!=members[pos]['sha256']:raise ValueError('unrelated DOM/Layout Node changed')
 shutil.copyfile(library,candidate/'liblagom-web.a');unchanged=[r['name']for r in native if r['name']!='liblagom-web.a']
 if len(unchanged)!=77 or any(sha(candidate/n)!=next(r['sha256']for r in native if r['name']==n)for n in unchanged):raise ValueError('unrelated native leaf changed')
 shutil.copyfile(parent/'descriptor.json',candidate/'parser-parent-descriptor.json');shutil.copyfile(parent/'audit-summary.json',candidate/'parser-parent-audit.json');manifest=json.loads((candidate/'archive-manifest.json').read_text());manifest['directory']=str(candidate)
 for r in manifest['archives']:r.update(source=str(candidate/r['name']),sha256=sha(candidate/r['name']))
 write(candidate/'archive-manifest.json',manifest);audit=json.loads((candidate/'audit-summary.json').read_text());audit.update(complete=False,accepted=False);audit['provenance']['manifest_sha256']=sha(candidate/'archive-manifest.json');audit['uncovered'].append({'reason':'Parser cancellation regression and ARM object; live Google caller established, no child guest qualification.'});write(candidate/'audit-summary.json',audit)
 identities=lambda rows:[{k:r[k]for k in ['name','sha256','offset']}for r in rows]
 proof={'parent_descriptor_sha256':PARENT,'before':identities(members),'after':identities(after),'replacements':{str(i):{'name':members[i]['name'],'old':members[i]['sha256'],'new':sha(shadow/members[i]['name'])}for i in replacements},'symbol_index':{symbol:598},'unchanged_native_leaves':unchanged,'recipe_sha256':sha(Path(__file__)),'archive_helper_sha256':HELPER_PIN,'accepted':False,'published':False,'guest_acceptance':False};write(candidate/'parser-abort.json',proof)
 descriptor.update(id='parser-abort745-draft01',os_only=False,accepted=False,packager_sha256=sha(Path(__file__)));descriptor['archives']=[row(candidate/r['name'])for r in descriptor['archives']];names=[r['name']for r in descriptor['evidence']]+['parser-parent-descriptor.json','parser-parent-audit.json','parser-abort.json'];descriptor['evidence']=[row(candidate/n)for n in names];write(candidate/'descriptor.json',descriptor)
 for r in descriptor['archives']+descriptor['evidence']+[descriptor['bridge'],descriptor['resources']]:
  if sha(candidate/r['name'])!=r['sha256']:raise ValueError('draft closure changed')
 for path in candidate.iterdir():path.chmod(0o444)
 candidate.chmod(0o555);write(out/'result.json',{'candidate':str(candidate),'descriptor_sha256':sha(candidate/'descriptor.json'),'accepted':False,'published':False,'image_or_guest':False,'changed_occurrences':sorted(replacements),'members':len(after),'unchanged_native_leaves':77,'all_other_member_occurrences_unchanged':True,'symbol_index_correct':True});print((out/'result.json').read_text())
if __name__=='__main__':main()
