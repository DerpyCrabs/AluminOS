#!/usr/bin/env python3
"""CPU raster core only: no fake default fonts/codecs/GPU or LibWeb package."""
import json, os, shlex, socket, sys
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark 2 only')
arch=sys.argv[1]
if arch not in ('aarch64','x86_64'): raise SystemExit('Bad arch')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
mode=sys.argv[2] if len(sys.argv)>2 else 'core'
if mode not in ('core','fonts'): raise SystemExit('Bad mode')
b=w/f'build/{arch}-skia-{mode}';b.mkdir(parents=True,exist_ok=True)
llvm=w/'host/usr/lib/llvm-19/bin'
args={'target_os':'aluminos','target_cpu':{'aarch64':'arm64','x86_64':'x64'}[arch],
      'is_official_build':True,'is_component_build':False,'ar':str(llvm/'llvm-ar'),
      'is_trivial_abi':False,'extra_cflags':['-DSK_BUILD_FOR_UNIX','-Wno-error','-fno-pic','-fno-pie']}
for lang,compiler,env in [('c','clang','BROWSER_TARGET_CFLAGS'),('cxx','clang++','BROWSER_TARGET_CXXFLAGS')]:
    wrapper=b/f'{lang}-driver'
    argv=[str(llvm/compiler),*shlex.split(os.environ[env])]
    wrapper.write_text('#!/usr/bin/python3\nimport os,sys\na='+repr(argv)+'\nos.execv(a[0],a+sys.argv[1:])\n')
    wrapper.chmod(0o755)
    args['cc' if lang=='c' else 'cxx']=str(wrapper)
for option in ('enable_tools','enable_gpu_debug_layers','enable_ganesh','enable_graphite','enable_pdf',
               'enable_skottie','enable_svg','enable_precompile','use_gl','use_vulkan','use_metal','use_dawn',
               'use_expat','use_fontconfig','use_freetype','use_harfbuzz','use_icu','use_piex',
               'use_libjpeg_turbo_decode','use_libjpeg_turbo_encode','use_libpng_decode','use_libpng_encode',
               'use_libwebp_decode','use_libwebp_encode','use_wuffs','use_dng_sdk','use_zlib','use_xps'):
    args['skia_'+option]=False
for option in ('jpeg','png','webp'): args['skia_use_no_'+option+'_encode']=True
if mode=='fonts':
    for option in ('freetype','fontconfig','harfbuzz','icu'):
        args['skia_use_'+option]=True
    args.update(skia_use_system_freetype2=True,skia_use_system_harfbuzz=True,skia_use_system_icu=True,
                skia_system_freetype2_include_path=str(w/f'sysroots/{arch}/usr/include/freetype2'),
                skia_system_harfbuzz_include_path=str(w/f'sysroots/{arch}/usr/include/harfbuzz'))
(b/'args.gn').write_text('\n'.join(k+' = '+json.dumps(v) for k,v in args.items())+'\n')
