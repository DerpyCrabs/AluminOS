#!/usr/bin/env python3
"""Compile the native platform object using the selected pinned target DB."""
import argparse,hashlib,json,os,shlex,subprocess
from pathlib import Path
def build_command(row,cache,source,output,target,diagnostic_controls=False):
    if target not in ('aarch64','x86_64'):raise ValueError('unsupported audio target')
    original={'aarch64':'/home/crab/Projects/AluminOS-closure15-normal01/work',
              'x86_64':'/home/crab/Projects/AluminOS-cxx-entry'}[target]
    args=shlex.split(row['command'])
    if [x for x in args if x.startswith('--target=')]!=[f'--target={target}-unknown-aluminos']:
        raise ValueError('compile database target differs from explicit audio target')
    args=[x.replace(original,str(cache/'work')) for x in args]
    args[0]=str(cache/'work/host/usr/lib/llvm-19/bin/clang++')
    args[args.index('-c')+1]=str(source/'PlaybackStream.cpp')
    args[args.index('-o')+1]=str(output.resolve())
    args+=['-I'+str(source)]
    if diagnostic_controls:args+=['-DALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS=1']
    return args

def main():
    p=argparse.ArgumentParser();p.add_argument('--cache',type=Path,required=True);p.add_argument('--output',type=Path,required=True);p.add_argument('--diagnostic-controls',action='store_true');p.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64');a=p.parse_args()
    cache=a.cache.resolve();source=Path(__file__).resolve().parent
    row=next(e for e in json.loads((cache/'compile_commands.json').read_text()) if e['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
    args=build_command(row,cache,source,a.output,a.target,a.diagnostic_controls)
    compiler=Path(args[0])
    assert hashlib.sha256(compiler.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1','unreviewed compiler'
    headers=['LibMedia/Audio/PlaybackStream.h','LibMedia/Audio/SampleSpecification.h','LibMedia/Sinks/AudioMixingSink.h','LibCore/ThreadedPromise.h']
    provenance={'architecture':a.target,'source':{p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in [source/'PlaybackStream.cpp',source/'audio-v1.h',source/'period.h',source/'audio-diagnostic.h']},'headers':{name:hashlib.sha256((cache/'work/native-source/ladybird/Libraries'/name).read_bytes()).hexdigest() for name in headers},'compiler_sha256':hashlib.sha256(compiler.read_bytes()).hexdigest(),'command':args}

    a.output.parent.mkdir(parents=True,exist_ok=True)
    a.output.with_suffix('.command.json').write_text(json.dumps(args,indent=2)+'\n')
    subprocess.run(args,cwd=cache/f'work/build/{a.target}-browser',env=dict(os.environ,LD_LIBRARY_PATH=str(cache/'work/host/usr/lib/aarch64-linux-gnu')),check=True)
    provenance['object_sha256']=hashlib.sha256(a.output.read_bytes()).hexdigest()
    a.output.with_suffix('.provenance.json').write_text(json.dumps(provenance,indent=2)+'\n')
    print(provenance['object_sha256'],a.output)

if __name__=='__main__':main()
