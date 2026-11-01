"""Compile one modal-focus shadow member; preserve SDK and existing candidates."""
import argparse,hashlib,json,os,shlex,subprocess
from pathlib import Path
SOURCE='79f9716fdf923aee210ec6d7dcbab8473ab2669371f1672690ba07a596b4d8ce'
DATABASE='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
OLD='/home/crab/Projects/AluminOS-closure15-normal01/work'
RELATIVE='Libraries/LibWeb/HTML/HTMLDialogElement.cpp'
BEFORE="    // FIXME: 16. Set subject's previously focused element to the focused element."
AFTER="    // 16. Set subject's previously focused element to the focused element.\n    subject.m_previously_focused_element = subject.document().focused_area();"
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def patched(text):
 if hashlib.sha256(text.encode()).hexdigest()!=SOURCE or text.count(BEFORE)!=1:raise ValueError('pinned modal source required')
 return text.replace(BEFORE,AFTER)
def compile_member(source,sdk,database,output):
 source=source.resolve();sdk=sdk.resolve();database=database.resolve();output=output.absolute()
 if os.uname().machine!='aarch64' or output.resolve()!=output or output.exists() or output.is_relative_to(sdk) or source.is_relative_to(output):raise ValueError('fresh external ARM shadow output required')
 if sha(source)!=SOURCE or sha(database)!=DATABASE:raise ValueError('source/database pin mismatch')
 compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
 if sha(compiler)!=COMPILER:raise ValueError('pinned compiler required')
 rows=[r for r in json.loads(database.read_text()) if r['file']==OLD+'/native-source/ladybird/'+RELATIVE]
 if len(rows)!=1:raise ValueError('one original modal command required')
 row=rows[0];original=shlex.split(row['command']);args=[a.replace(OLD,str(sdk))for a in original]
 if args[0]!=str(compiler)or [a for a in args if a.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']or not all(a in args for a in ['-ffreestanding','-march=armv8-a','-mtp=el1','-mno-outline-atomics']):raise ValueError('native ARM compiler contract differs')
 if args.count('-c')!=1 or args.count('-o')!=1:raise ValueError('one source/output required')
 text=patched(source.read_text());output.mkdir(parents=True);shadow=output/'HTMLDialogElement.cpp';shadow.write_text(text);(output/'original.cpp').write_bytes(source.read_bytes());(output/'recipe.py').write_bytes(Path(__file__).read_bytes())
 obj=output/'HTMLDialogElement.cpp.o';args[args.index('-c')+1]=str(shadow);args[args.index('-o')+1]=str(obj)
 command={'original':row,'argv':args,'cwd':row['directory'].replace(OLD,str(sdk))};(output/'command.json').write_text(json.dumps(command,indent=2)+'\n')
 env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')}
 with(output/'compile.log').open('wb')as log:run=subprocess.run(args,cwd=command['cwd'],env=env,stdout=log,stderr=subprocess.STDOUT)
 record={'scope':__doc__,'source_sha256':SOURCE,'shadow_sha256':sha(shadow),'database_sha256':DATABASE,'compiler_sha256':COMPILER,'recipe_sha256':sha(Path(__file__)),'command_sha256':sha(output/'command.json'),'exit':run.returncode,'sdk_source_unchanged':sha(source)==SOURCE,'archive_or_candidate_modified':False}
 if run.returncode==0:record['object_sha256']=sha(obj);record['object_bytes']=obj.stat().st_size
 (output/'result.json').write_text(json.dumps(record,indent=2)+'\n')
 if run.returncode:raise SystemExit('shadow member compilation failed; retained')
 print(json.dumps(record,indent=2))
if __name__=='__main__':
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('sdk',type=Path);p.add_argument('database',type=Path);p.add_argument('output',type=Path);a=p.parse_args();compile_member(a.source,a.sdk,a.database,a.output)
