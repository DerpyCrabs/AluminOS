"""Isolated Ganesh PaintingSurface adapter; never rewrites the CPU SDK."""
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target

SOURCE = '41d4c1327a678c351e9d6481a99493074750b0afab39233f1ab619f0b0627ac3'


def patch(text):
    old='SkSurfaces::RenderTarget(context->sk_context(), skgpu::Budgeted::kNo, image_info);'
    if text.count(old)!=1:
        raise ValueError('one GPU surface origin anchor required')
    return text.replace(old,'SkSurfaces::RenderTarget(context->sk_context(), skgpu::Budgeted::kNo, image_info, 0, kTopLeft_GrSurfaceOrigin, nullptr);')


def compile_adapter(database, output, environment):
    root=Path(__file__).resolve().parents[2]
    output=Path(output).resolve()
    if not any(part in ('target','artifacts') for part in output.parts):
        raise ValueError('GPU adapter output must be generated storage')
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGfx/PaintingSurface.cpp')]
    if len(rows)!=1: raise ValueError('one PaintingSurface compile command required')
    row=rows[0];flags=shlex.split(row['command'])
    target(flags,'x86_64');authenticate(flags)
    source=Path(row['file']);sha=lambda p:hashlib.sha256(Path(p).read_bytes()).hexdigest()
    if sha(source)!=SOURCE: raise ValueError('PaintingSurface SDK source changed')
    output.mkdir(parents=True,exist_ok=True)
    generated=output/'PaintingSurface.cpp';generated.write_text(patch(source.read_text()))
    # Do not enable USE_VULKAN: that selects Ladybird's Linux external-memory
    # context. Ganesh uses the native borrowed device through our adapter.
    flags[1:1]=['-DSK_GANESH','-DSK_VULKAN','-DSK_RELEASE','-DSK_USE_INTERNAL_VULKAN_HEADERS',
                 '-I'+str(root/'toolchains/mesa'),'-I'+str(Path(database).resolve().parents[2]/'native-source/skia/include/third_party/vulkan'),
                 '-I'+str(Path(__file__).resolve().parent)]
    records={}
    for name,path in [('PaintingSurface',generated),('NativeSkiaBackend',Path(__file__).with_name('NativeSkiaBackend.cpp')),('skia_native_probe',root/'toolchains/mesa/skia_native_probe.cpp'),('NativeGpuWork',Path(__file__).with_name('NativeGpuWork.cpp'))]:
        command=flags[:];command[command.index('-c')+1]=str(path)
        obj=output/(name+'.o');command[command.index('-o')+1]=str(obj)
        subprocess.run(['ccache',*command],cwd=row['directory'],env=environment,check=True)
        records[name]={'source':sha(path),'object':sha(obj),'command':command}
    import shutil
    libraries=[]
    for name in ('gfx','core','coreminimal','threading','compress','crypto','filesystem'):
        source_archive=Path(row['directory'])/'lib'/('liblagom-'+name+'.a')
        copied=output/source_archive.name
        shutil.copyfile(source_archive,copied)
        libraries.append({'name':copied.name,'sha256':sha(copied)})
    (output/'libraries.txt').write_text(''.join(p['name']+'\n' for p in libraries))
    (output/'manifest.json').write_text(json.dumps({'sdk_source':sha(source),'recipe':sha(__file__),'objects':records,'libraries':libraries,'runtime_verified':False},indent=2)+'\n')
