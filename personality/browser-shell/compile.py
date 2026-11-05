#!/usr/bin/env python3
"""Compile additive UI-only sources with the pinned ARM or x86 closure flags."""
import sys
sys.dont_write_bytecode=True
import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
from compile_inputs import load,authenticate,sha,stage_headers

parser=argparse.ArgumentParser()
parser.add_argument('compile_commands',type=Path)
parser.add_argument('output',type=Path)
parser.add_argument('--gpu-surfaces',action='store_true')
parser.add_argument('--input-probe',action='store_true')
parser.add_argument('--target',choices=('aarch64','x86_64'))
args=parser.parse_args()
if args.gpu_surfaces and args.target != "x86_64": raise SystemExit("GPU surfaces require x86_64")
entry,flags,arch=load(args.compile_commands,args.target)
compiler,libraries=authenticate(flags)
source=Path(__file__).resolve().parent
output=args.output.resolve()
if not any(part in ('target','artifacts') for part in output.parts):
    raise SystemExit('generated output requires target/ or artifacts/')
output.mkdir(parents=True,exist_ok=True)
environment=dict(os.environ,LD_LIBRARY_PATH=str(libraries),PYTHONDONTWRITEBYTECODE='1',CCACHE_COMPILERCHECK='content')
for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):environment.pop(key,None)
include,headers=stage_headers(source.parents[1],output,arch)
records={'headers':headers,'target':arch,'compiler':sha(compiler),'compile_commands':sha(args.compile_commands),
         'native_surfaces':'-DALUMINOS_NATIVE_SURFACES=1' in flags,'sources':{},
         'helper':sha(__file__),'input_selection':sha(source/'compile_inputs.py')}
records['display_abi']=sha(source/'../libc/browser/include/aluminos/display-v1.h')
for header in source.glob('*.h'):records['sources'][header.name]=sha(header)
for name in ('ShellView','Bindings','Embedding','NativeBridge'):
    command=flags[:]
    if args.gpu_surfaces: command.insert(1,"-DALUMINOS_GPU_SURFACES=1")
    if include:command.insert(1,'-I'+str(include))
    if args.input_probe:command.insert(command.index('-c'),'-DALUMINOS_SHELL_INPUT_PROBE')
    command[command.index('-o')+1]=str(output/(name+'.o'))
    command[command.index('-c')+1]=str(source/(name+'.cpp'))
    records['sources'][name+'.cpp']=sha(source/(name+'.cpp'))
    command=['ccache', *command]
    (output/(name+'-command.json')).write_text(json.dumps(command,indent=2)+'\n')
    print(shlex.join(command),flush=True)
    subprocess.run(command,cwd=entry['directory'],env=environment,check=True)
from render_trace import compile_renderer
records['renderer']=compile_renderer(args.compile_commands,output,arch,environment,args.gpu_surfaces)
if args.gpu_surfaces:
    from gpu_backing import compile_backing
    records['gpu_backing']=compile_backing(args.compile_commands,output,environment)
from frame_recording import compile_recording
records['frame_recording']=compile_recording(args.compile_commands,output,arch,environment,args.gpu_surfaces)
from heap_context import compile_allocators
records["heap_allocators"]=compile_allocators(args.compile_commands,output,arch,environment)
from gc_roots import compile_collector
records['collector']=compile_collector(args.compile_commands,output,arch,environment)
from ephemerons import compile_weak_map
records['weak_map']=compile_weak_map(args.compile_commands,output,arch,environment)
from background_media import compile_event_loop
records['background_media']=compile_event_loop(args.compile_commands,output,arch,environment)
from css_syntax_cache import compile_cache as compile_css_cache
records['css_syntax_cache']=compile_css_cache(args.compile_commands,output,arch,environment)
from font_selection_build import compile_fonts,compile_font_computer
records['font_selection']=compile_fonts(args.compile_commands,output,arch,environment)
records['font_computer']=compile_font_computer(args.compile_commands,output,arch,environment)
from audio_mixer import compile_mixer
records['audio_mixer']=compile_mixer(args.compile_commands,output,arch,environment)
from timer_tasks import compile_timers
records['timer_tasks']=compile_timers(args.compile_commands,output,arch,environment)
from user_timing import compile_observer
records["user_timing"]=compile_observer(args.compile_commands,output,arch,environment)
from module_validation import compile_module
records['module_validation']=compile_module(args.compile_commands,output,arch,environment)
from raster_pipeline import compile_raster
records['raster_pipeline']=compile_raster(args.compile_commands,output,arch,environment)
from http_cache_build import compile_cache
records['http_cache']=compile_cache(args.compile_commands,output,arch,environment)
(output/'provenance.json').write_text(json.dumps(records,indent=2)+'\n')
