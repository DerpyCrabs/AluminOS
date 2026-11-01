"""Build one fresh offline focus-repair draft; never publish a store/default."""
import argparse,importlib.util,json,os,shutil
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[3]
spec=importlib.util.spec_from_file_location('focus_archive',HERE/'archive.py');archive=importlib.util.module_from_spec(spec);spec.loader.exec_module(archive)
def write(path,value):path.write_text(json.dumps(value,indent=2)+'\n')
def row(path):return {'name':path.name,'sha256':archive.sha(path),'bytes':path.stat().st_size}
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('parent',type=Path);p.add_argument('evidence',type=Path);p.add_argument('sdk',type=Path);p.add_argument('output',type=Path);a=p.parse_args();parent=a.parent.resolve();evidence=a.evidence.resolve();sdk=a.sdk.resolve();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts')or out.is_relative_to(ROOT/'artifacts/trials')or any(out.is_relative_to(p)for p in [parent,evidence,sdk]):raise ValueError('fresh external offline draft output required')
 members=archive.admit_parent(parent);descriptor=json.loads((parent/'descriptor.json').read_text());native=descriptor['archives']+[descriptor['bridge'],descriptor['resources']];inputs=native+descriptor['evidence']
 if len(native)!=78 or len({r['name']for r in inputs})!=len(inputs):raise ValueError('closed parent input set differs')
 for r in inputs:
  path=parent/r['name']
  if Path(r['name']).name!=r['name']or path.is_symlink()or not path.is_file()or archive.sha(path)!=r['sha256']:raise ValueError('parent leaf differs')
 paths={295:evidence/'removal-build02/Document.cpp.o',318:evidence/'removal-build01/Node.cpp.o',479:evidence/'removal-build01/Focus.cpp.o',498:evidence/'shadow01/HTMLDialogElement.cpp.o'}
 if any(p.is_symlink()or not p.is_file()for p in paths.values()):raise ValueError('regular repair objects required')
 replacements={i:p.read_bytes()for i,p in paths.items()};archive.admit_repair(replacements)
 tool=evidence/'tools/llvm-ar'
 if archive.sha(tool)!=archive.AR:raise ValueError('pinned archive tool required')
 out.mkdir(parents=True);candidate=out/'candidate';candidate.mkdir();(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'archive.py').write_bytes((HERE/'archive.py').read_bytes())
 for r in inputs:shutil.copyfile(parent/r['name'],candidate/r['name'])
 library,after,index=archive.rebuild(members,replacements,tool,sdk,out/'rebuild')
 checks={'_ZN3Web3DOM4Node6removeEb':318,'_ZN3Web6Layout4NodeC2ERNS_3DOM8DocumentEPNS2_4NodeE':archive.LAYOUT[0]}
 helper=[n for n in archive.defined_symbols(replacements[295])if 'fixup_focus_after_removal'in n]
 if len(helper)!=1:raise ValueError('one Document fixup definition required')
 checks[helper[0]]=295
 if any(index.get(symbol)!=[after[position]['offset']]for symbol,position in checks.items()):raise ValueError('rebuilt symbol index differs')
 shutil.copyfile(library,candidate/'liblagom-web.a')
 unchanged=[]
 for r in native:
  if r['name']=='liblagom-web.a':continue
  if archive.sha(candidate/r['name'])!=r['sha256']:raise ValueError('unrelated native leaf changed')
  unchanged.append(r['name'])
 if len(unchanged)!=77 or archive.sha(parent/'descriptor.json')!=archive.PARENT:raise ValueError('parent/input closure changed')
 shutil.copyfile(parent/'descriptor.json',candidate/'focus-parent-descriptor.json');shutil.copyfile(parent/'audit-summary.json',candidate/'focus-parent-audit.json')
 manifest=json.loads((candidate/'archive-manifest.json').read_text());manifest['directory']=str(candidate)
 for r in manifest['archives']:r.update(source=str(candidate/r['name']),sha256=archive.sha(candidate/r['name']))
 write(candidate/'archive-manifest.json',manifest)
 audit=json.loads((candidate/'audit-summary.json').read_text());audit.update(complete=False,accepted=False);audit['provenance']['manifest_sha256']=archive.sha(candidate/'archive-manifest.json');audit['uncovered'].append({'reason':'Focus-removal repair has source regressions; actual guest qualification remains open.'});write(candidate/'audit-summary.json',audit)
 identities=lambda rows:[{k:r[k]for k in ['name','sha256','offset']}for r in rows]
 proof={'parent_descriptor_sha256':archive.PARENT,'changed_archive':'liblagom-web.a','before':identities(members),'after':identities(after),'replacements':{str(i):{'name':members[i]['name'],'old':members[i]['sha256'],'new':archive.digest(data),'object_source':str(paths[i])}for i,data in replacements.items()},'layout_unchanged':after[archive.LAYOUT[0]]['sha256']==archive.LAYOUT[1],'symbol_index':checks,'unchanged_native_leaves':unchanged,'llvm_ar_sha256':archive.AR,'recipe_sha256':archive.sha(Path(__file__)),'archive_helper_sha256':archive.sha(HERE/'archive.py'),'accepted':False,'guest_acceptance':False}
 write(candidate/'focus-repair.json',proof)
 descriptor.update(id='focusfix099-draft01',os_only=False,accepted=False,packager_sha256=archive.sha(Path(__file__)))
 descriptor['archives']=[row(candidate/r['name'])for r in descriptor['archives']]
 names=[r['name']for r in descriptor['evidence']]+['focus-parent-descriptor.json','focus-parent-audit.json','focus-repair.json'];descriptor['evidence']=[row(candidate/n)for n in names];write(candidate/'descriptor.json',descriptor)
 for r in descriptor['archives']+descriptor['evidence']+[descriptor['bridge'],descriptor['resources']]:
  if archive.sha(candidate/r['name'])!=r['sha256']:raise ValueError('draft closure differs')
 for path in candidate.iterdir():path.chmod(0o444)
 candidate.chmod(0o555)
 result={'candidate':str(candidate),'descriptor_sha256':archive.sha(candidate/'descriptor.json'),'accepted':False,'changed_occurrences':sorted(replacements),'unchanged_native_leaves':len(unchanged),'members':len(after),'layout_unchanged':proof['layout_unchanged'],'symbol_index_correct':True,'published':False,'image_or_guest':False};write(out/'result.json',result);print(json.dumps(result,indent=2))
if __name__=='__main__':main()
