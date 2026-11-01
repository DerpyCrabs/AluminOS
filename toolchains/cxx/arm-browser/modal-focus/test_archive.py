"""Remote ARM archive controls only; never packages the real candidate."""
import argparse,importlib.util,json,os
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[3]
spec=importlib.util.spec_from_file_location('focus_archive',HERE/'archive.py');archive=importlib.util.module_from_spec(spec);spec.loader.exec_module(archive)
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('evidence',type=Path);p.add_argument('parent',type=Path);p.add_argument('sdk',type=Path);p.add_argument('output',type=Path);a=p.parse_args();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.exists()or out.resolve()!=out or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh ARM fixture output required')
 # Only these five-member fixture archives are written. The parent is read.
 rows=archive.admit_parent(a.parent);out.mkdir(parents=True);(out/'executed.py').write_bytes(Path(__file__).read_bytes());(out/'archive.py').write_bytes((HERE/'archive.py').read_bytes());tool=a.evidence/'tools/llvm-ar'
 files={295:a.evidence/'removal-build02/Document.cpp.o',318:a.evidence/'removal-build01/Node.cpp.o',479:a.evidence/'removal-build01/Focus.cpp.o',498:a.evidence/'shadow01/HTMLDialogElement.cpp.o'}
 replacements={i:p.read_bytes()for i,p in files.items()};archive.admit_repair(replacements)
 before=[rows[318],rows[archive.LAYOUT[0]],rows[479],rows[498],rows[295]]
 library,base,index=archive.rebuild(before,{},tool,a.sdk,out/'baseline')
 changed,after,index=archive.rebuild(base,{0:replacements[318],2:replacements[479],3:replacements[498],4:replacements[295]},tool,a.sdk,out/'changed')
 if [r['name']for r in after]!=['Node.cpp.o','Node.cpp.o','Focus.cpp.o','HTMLDialogElement.cpp.o','Document.cpp.o']:raise ValueError('duplicate occurrence lost')
 if index.get('_ZN3Web3DOM4Node6removeEb')!=[after[0]['offset']]:raise ValueError('DOM symbol index points elsewhere')
 ctor='_ZN3Web6Layout4NodeC2ERNS_3DOM8DocumentEPNS2_4NodeE'
 if index.get(ctor)!=[after[1]['offset']]:raise ValueError('Layout symbol index points elsewhere')
 helper=[n for n in archive.defined_symbols(replacements[295])if 'fixup_focus_after_removal'in n]
 if len(helper)!=1 or index.get(helper[0])!=[after[4]['offset']]:raise ValueError('new Document helper index points elsewhere')
 controls=[]
 def reject(name,action):
  try:action()
  except ValueError:controls.append(name);return
  raise ValueError('control accepted: '+name)
 expected={0:replacements[318],2:replacements[479],3:replacements[498],4:replacements[295]}
 wrong=[dict(r)for r in after];wrong[1]=dict(wrong[1],sha256=after[0]['sha256'])
 reject('wrong-duplicate-changed',lambda:archive.validate_delta(base,wrong,expected))
 reject('duplicates-reordered',lambda:archive.validate_delta(base,[after[1],after[0],*after[2:]],expected))
 reject('member-missing',lambda:archive.validate_delta(base,after[:-1],expected))
 reject('member-extra',lambda:archive.validate_delta(base,after+[after[-1]],expected))
 reject('replacement-not-applied',lambda:archive.validate_delta(base,base,expected))
 reject('layout-as-dom-repair',lambda:archive.admit_repair({**replacements,318:rows[archive.LAYOUT[0]]['data']}))
 reject('rejected-old-document',lambda:archive.admit_repair({**replacements,295:(a.evidence/'removal-build01/Document.cpp.o').read_bytes()}))
 reject('repair-member-missing',lambda:archive.admit_repair({i:v for i,v in replacements.items()if i!=295}))
 reject('output-reuse',lambda:archive.rebuild(base,expected,tool,a.sdk,out/'changed'))
 result={'scope':__doc__,'parent_descriptor_sha256':archive.sha(a.parent/'descriptor.json'),'llvm_ar_sha256':archive.sha(tool),'source_sha256':archive.sha(HERE/'archive.py'),'baseline_sha256':archive.sha(library),'changed_sha256':archive.sha(changed),'parent_members':len(rows),'fixture_members':len(after),'Layout_unchanged':after[1]['sha256']==base[1]['sha256'],'namespace_symbol_index_correct':True,'rejections':controls,'candidate_created':False};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
