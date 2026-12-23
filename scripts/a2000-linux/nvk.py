"""Build the guest-only NVK ICD from Mesa objects and the Rust Nova backend."""
import json
import os
import re
from pathlib import Path
import shlex
import shutil
import sys
import subprocess

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / 'target/mesa'
SOURCE = CACHE / 'host-source'
NOVA = Path.home() / 'Projects/a2000-linux'
BUILD = NOVA / 'mesa-nvk'
STOCK = 'src/nouveau/vulkan/libvulkan_nouveau.so'
ICD = 'libvulkan_nova.so'


def build_units(build, commands, common, run, source, patch, units):
    """Compile the affected units privately using their pinned build commands."""
    directory = build / ('nova-' + patch)
    directory.mkdir(exist_ok=True)
    for name in units:
        shutil.copyfile(SOURCE / source / name, directory / name)
    run('git', 'apply', Path(__file__).with_name(patch + '.patch').resolve(), cwd=directory)
    for name in units:
        obj, = [o for o in common if Path(o).name == name + '.o']
        cmd, = [shlex.split(c) for c in commands if c.endswith('/' + name)]
        for flag, extension in [('-o', '.o'), ('-MQ', '.o'), ('-MF', '.o.d')]:
            cmd[cmd.index(flag) + 1] = str(directory / (name + extension))
        cmd[-1] = str(directory / name)
        run(*cmd)
        common[common.index(obj)] = str(directory / (name + '.o'))


def build():
    pin = json.loads((ROOT / 'toolchains/mesa/sources.json').read_text())['mesa']
    if json.loads((SOURCE / 'aluminos-source.json').read_text()) != pin:
        raise RuntimeError('Mesa host generator cache does not match the project pin')
    bins = ['host-build/src/compiler/clc', 'host-build/src/compiler/spirv',
            'host-tools/bin', 'host-python/bin']
    env = dict(os.environ, PATH=':'.join([*(str(CACHE / b) for b in bins), os.environ['PATH']]),
               NOVA_BINDINGS=str(BUILD / 'nova.rs'))

    def run(*cmd, cwd=BUILD):
        subprocess.run(cmd, check=True, env=env, cwd=cwd)

    opts = ('-Dplatforms=wayland,x11', '-Dvideo-codecs=h264dec,h265dec,av1dec')
    marker = BUILD / '.nova-meson-opts'
    if not (BUILD / 'build.ninja').exists():
        run('python3', '-m', 'mesonbuild.mesonmain', 'setup', BUILD, SOURCE,
            '-Dgallium-drivers=', '-Dvulkan-drivers=nouveau',
            '-Dglx=disabled', '-Degl=disabled', '-Dopengl=false', '-Dgles1=disabled',
            '-Dgles2=disabled', '-Dgbm=disabled', '-Dbuild-tests=false', '-Dmesa-clc=system',
            '-Dllvm=disabled', '--buildtype=release',
            '--wrap-mode=nodownload', *opts, cwd=CACHE)
        marker.write_text('\n'.join(opts) + '\n')
    elif not marker.exists() or marker.read_text().strip().splitlines() != list(opts):
        run('python3', '-m', 'mesonbuild.mesonmain', 'configure', BUILD, *opts, cwd=CACHE)
        marker.write_text('\n'.join(opts) + '\n')
    run('ninja', '-j10', STOCK)
    commands = json.loads((BUILD / 'compile_commands.json').read_text())
    entry = next(x for x in commands if x['file'].endswith('/nvkmd.c'))
    flags = [x for x in shlex.split(entry['command']) if x.startswith(('-D', '-I', '-U'))]
    header = NOVA / 'linux/include/uapi/drm/nova_drm.h'
    (BUILD / 'nova.h').write_text('#include "nvkmd/nvkmd.h"\n#include <fcntl.h>\n#include <xf86drm.h>\n'
                                  '#include "vk_drm_syncobj.h"\n#include <sys/mman.h>\n'
                                  f'#include "{header}"\n'
                                  'enum { NOVA_PRIME_FLAGS = DRM_CLOEXEC | DRM_RDWR };\n')
    run('bindgen', 'nova.h', '--no-doc-comments', '--with-derive-default',
        '--allowlist-type', 'nvkmd_.*|_drmDevice|drm_nova_.*|vk_drm_syncobj',
        '--allowlist-var', 'DRM_(NODE_(RENDER|PRIMARY)|BUS_PCI|IOCTL_NOVA_.*|NOVA_INFO_.*)|NV_DEVICE_TYPE_DIS|NOVA_PRIME_FLAGS|MAP_SHARED|PROT_(READ|WRITE)',
        '--allowlist-function', 'drmGetVersion|drmFreeVersion|drmIoctl|drmPrimeHandleToFD|drmPrimeFDToHandle|drmCloseBufferHandle|drmSyncobj(Create|Destroy|ImportSyncFile|Transfer|Signal|Wait|TimelineSignal|TimelineWait)|mmap|munmap|nvkmd_mem_init|vk_drm_syncobj_get_type',
        '--opaque-type', 'vk_device|vk_object_base',
        '--no-layout-tests', '-o', 'nova.rs', '--', *flags, '-I/usr/include/libdrm')
    backend = ROOT / 'drivers/linux-a2000/nvkmd.rs'
    run('rustc', '--test', '--edition=2021', '-O', backend, '-l', 'drm', '-o', 'nova-tests')
    run('./nova-tests')

    # Use the same rustc and working directory as Mesa to share its std runtime.
    run('rustc', '--crate-type=staticlib', '--edition=2021', '-O',
        '-Cpanic=abort', '-Crelocation-model=pic', backend,
        '-o', 'libnova_backend.a')

    # Use the pinned Mesa link line and its common NVKMD dispatch. Substitute
    # only the physical-device factory, excluding every Nouveau KMD object.
    def output(*cmd):
        return subprocess.check_output(cmd, cwd=BUILD, text=True, env=env).splitlines()

    # Apply the same zero-reference SPS fix as AluminOS. The host generator
    # checkout and its stock archive remain pristine for other builds.
    sys.path.insert(0, str(ROOT / 'toolchains/mesa'))
    from target_nvk_rust import adapt_h264
    commands = output('ninja', '-t', 'commands', STOCK)
    link = shlex.split(commands[-1])
    rust, = (shlex.split(c) for c in commands if '--crate-name nvk_rs ' in c and c.endswith('/vulkan/rust/lib.rs'))
    stock_rs = 'src/nouveau/vulkan/libnvk_rs.a'
    nova_rs = 'libnvk_video.a'
    tree = BUILD / 'nova-video'
    shutil.copytree(SOURCE / 'src/nouveau/vulkan/rust', tree, dirs_exist_ok=True)
    h264 = tree / 'video/decode/h264.rs'
    h264.write_text(adapt_h264(h264.read_text()))
    rust[-1] = 'nova-video/lib.rs'
    rust[rust.index('link=' + stock_rs)] = 'link=' + nova_rs
    dep, = [a for a in rust if a.startswith('dep-info=')]
    rust[rust.index(dep)] = 'dep-info=nova-video.d'
    run(*rust)
    link[link.index(stock_rs)] = nova_rs
    archive = 'src/nouveau/vulkan/libnvk.a'
    objects = output('ar', 't', archive)
    common = [o for o in objects if not Path(o).name.startswith('nvkmd_nouveau_')]
    if len(common) == len(objects) or not all((BUILD / o).is_file() for o in common):
        raise RuntimeError('Unexpected Mesa archive layout')
    factory = next(o for o in common if Path(o).name == 'nvkmd_nvkmd.c.o')
    run('objcopy', '--redefine-sym=nvkmd_nouveau_try_create_pdev=nvkmd_nova_try_create_pdev',
        factory, 'nova_dispatch.o')
    common[common.index(factory)] = 'nova_dispatch.o'
    # The kernel owns the NVDEC SET_OBJECT and checks the firmware-selected
    # classEngineID using a real WFI before making a channel available. Only
    # replace the queue's SW-object initializer. Keep Mesa's H.264 path intact.
    build_units(BUILD, commands, common, run, 'src/nouveau/vulkan',
                'queue-alias', ('nvk_queue.c',))
    queue, = [o for o in common if Path(o).name == 'nvk_queue.c.o']
    init = 'nvk_push_video_decode_state_init'
    bound = 'nvkmd_nova_video_state'
    if not any(s.endswith(' U ' + init) for s in output('nm', '-u', queue)):
        raise RuntimeError('Unexpected Mesa NVDEC initializer')
    run('objcopy', f'--redefine-sym={init}={bound}', queue, 'nova_queue.o')
    common[common.index(queue)] = 'nova_queue.o'
    from nvk_uploads import build_uploads
    build_uploads(BUILD, commands, common, run)
    build_units(BUILD, commands, common, run, 'src/vulkan/wsi',
                'wayland-shm', ('wsi_common_wayland.c', 'wsi_common.c'))
    link[link.index(STOCK)] = ICD
    link[link.index('-Wl,-soname,libvulkan_nouveau.so')] = '-Wl,-soname,' + ICD
    link.remove('src/nouveau/winsys/libnouveau_ws.a')
    pos = link.index(archive)
    link[pos:pos + 1] = common
    link.insert(link.index('-Wl,--no-whole-archive') + 1, 'libnova_backend.a')
    run(*link, '-Wl,--exclude-libs,libnova_backend.a')
    symbols = output('nm', ICD)
    if (not any(s.endswith(' nvkmd_nova_try_create_pdev') for s in symbols) or
            not any(s.endswith(' ' + bound) for s in symbols) or
            any(' nvkmd_nouveau_' in s or ' nouveau_ws_' in s for s in symbols)):
        raise RuntimeError('Incorrect NVKMD backend linked')
    print(f'NVK Nova GR/COPY/NVDEC ICD Mesa {pin["revision"]}')


if __name__ == '__main__':
    build()
