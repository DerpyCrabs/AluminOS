#!/usr/bin/env python3
"""Create an owned Linux comparison disk from explicit runtime inputs only."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]

def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream,'sha256').hexdigest()


def prepare(work, invocation):
    from nvk_compression import configuration,marker
    compression=configuration(os.environ.get('ALUMINOS_VKQUAKE_LINUX_COMPRESSION','1'))
    build = json.loads((work/'build.json').read_text())
    if not build['passed']: raise ValueError('Linux build is incomplete')
    prefix = Path(build['prefix'])
    kernel_release = os.uname().release
    modules = Path('/usr/lib/modules')/kernel_release
    # Direct root boot is admitted only with the actual kernel's built-in drivers.
    for module in ('virtio_pci','virtio_blk','ext4'):
        if subprocess.check_output(['modprobe','--show-depends',module],text=True).strip() != 'builtin '+module:
            raise ValueError('comparison kernel needs an initramfs for '+module)
    output = work/'images'/str(time.time_ns())
    output.mkdir(parents=True)
    inputs = {}
    environment = dict(os.environ, LD_LIBRARY_PATH=str(prefix/'lib'))
    with tempfile.TemporaryDirectory(prefix='root-',dir=output) as temporary:
        root = Path(temporary)
        for name in ('usr/bin','usr/lib','etc','proc','sys','dev','run','tmp','var/lib/quake','var/log','var/lib/xkb','opt/quake/id1'):
            (root/name).mkdir(parents=True,exist_ok=True)
        for name,target in (('bin','usr/bin'),('sbin','usr/bin'),('lib','usr/lib'),('lib64','usr/lib'),('usr/lib64','lib'),('usr/sbin','bin')):
            (root/name).symlink_to(target)
        copied = set()
        def copy(source):
            source = Path(source)
            if source in copied:return
            if not source.is_absolute() or '..' in source.parts:raise ValueError('nonabsolute runtime input')
            destination = root/source.relative_to('/')
            destination.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(source,destination)
            destination.chmod(source.stat().st_mode & 0o777)
            inputs[str(source)] = digest(source)
            copied.add(source)
        def binary(source):
            source = Path(source);copy(source)
            process=subprocess.run(['ldd',str(source)],env=environment,text=True,capture_output=True)
            if process.returncode:raise ValueError('cannot resolve ELF dependencies: '+str(source)+' '+process.stderr)
            if 'not found' in process.stdout:raise ValueError(process.stdout)
            for line in process.stdout.splitlines():
                match=re.search(r'(?:=>\s+)?(/\S+)\s+\(',line)
                if match:copy(Path(match[1]))
        for name in ('bash','mount','modprobe','udevadm','sleep','sync','cat','mkdir','uname','env','dmesg','stdbuf','xkbcomp','xdpyinfo','xrandr'):
            binary(Path(shutil.which(name) or '/missing') )
        (root/'usr/bin/sh').symlink_to('bash')
        binary(Path('/usr/lib/Xorg'))
        binary(Path('/usr/lib/systemd/systemd-udevd'))
        binary(Path('/usr/lib/coreutils/libstdbuf.so'))
        for source in Path('/usr/lib').glob('libnss_files.so*'):binary(source)
        for stem in ('libudev.so','libdrm.so','libgbm.so','libasound.so','libvulkan.so','libxkbcommon.so'):
            for source in Path('/usr/lib').glob(stem+'*'):binary(source)
        for source in Path('/usr/lib/alsa-lib').glob('*.so'):binary(source)
        # Xorg has no compositor; Present/DRI3 supports the game's requested
        # immediate mode. Its runtime is captured independently of pinned NVK.
        for source in Path('/usr/lib/xorg/modules').rglob('*.so'):binary(source)
        for stem in ('libEGL.so','libEGL_mesa.so','libGLdispatch.so','libGLX.so','libGLX_mesa.so','libGL.so','libgallium-',
                     'libX11.so','libXext.so','libXcursor.so','libXi.so','libXfixes.so','libXrandr.so','libXss.so'):
            for source in Path('/usr/lib').glob(stem+'*'):binary(source)
        for driver in ('nouveau', 'iris'):
            binary(Path('/usr/lib/dri')/(driver+'_dri.so'))
        for source in Path('/usr/lib/gbm').glob('*.so*'):binary(source)
        for tree in ('/usr/share/X11/xkb','/usr/share/glvnd/egl_vendor.d','/usr/share/libinput'):
            for source in Path(tree).rglob('*'):
                if source.is_file():copy(source)
        copy(Path('/usr/share/X11/xorg.conf.d/40-libinput.conf'))
        for source in (prefix/'lib').glob('*.so*'):binary(source)
        binary(Path(build['executable']))
        for source in (prefix/'share/vulkan/icd.d').glob('*.json'):copy(source)
        for source in Path('/usr/share/alsa').rglob('*'):
            if source.is_file():copy(source)
        for name in ('50-udev-default.rules','60-input-id.rules','60-persistent-input.rules','60-drm.rules'):
            copy(Path('/usr/lib/udev/rules.d')/name)
        for name in ('passwd','group'):
            (root/'etc'/name).write_text('root:x:0:0:root:/root:/bin/sh\n' if name=='passwd' else 'root:x:0:\n')
        (root/'etc/nsswitch.conf').write_text('passwd: files\ngroup: files\n')
        for module in ('nouveau','i915','snd_hda_intel','snd_hda_codec_hdmi','virtio_input','evdev'):
            for line in subprocess.check_output(['modprobe','--show-depends',module],text=True).splitlines():
                if line.startswith('insmod '):copy(Path(line.split()[1]))
        for source in modules.glob('modules.*'):
            if source.is_file():copy(source)
        firmware = subprocess.check_output(['modinfo','nouveau','-F','firmware'],text=True).splitlines()
        for name in firmware:
            if not (name.startswith('nvidia/ga106/') or name.startswith('nvidia/ga102/gsp/')):continue
            for suffix in ('','.zst','.xz'):
                source=Path('/usr/lib/firmware')/(name+suffix)
                if source.is_file():copy(source);break
            else:raise ValueError('missing GPU firmware: '+name)
        for name in subprocess.check_output(['modinfo','i915','-F','firmware'],text=True).splitlines():
            if not name.startswith('i915/mtl_'):continue
            for suffix in ('','.zst','.xz'):
                source=Path('/usr/lib/firmware')/(name+suffix)
                if source.is_file():copy(source);break
        assets=Path(os.environ.get('ALUMINOS_VKQUAKE_ASSETS',ROOT/'target/vkquake-port/id1'))
        for name in ('pak0.pak','pak1.pak'):
            matches=[p for p in assets.iterdir() if p.name.lower()==name]
            if len(matches)!=1:raise ValueError('missing or ambiguous '+name)
            source=matches[0]
            shutil.copyfile(source,root/'opt/quake/id1'/name)
            inputs['game/'+name]=digest(source)
        icds = {}
        for driver in ('nouveau', 'intel'):
            paths = list((prefix/'share/vulkan/icd.d').glob(driver+'_icd*.json'))
            if len(paths)!=1: raise ValueError(f'expected one {driver} ICD, found {paths}')
            icds[driver] = paths[0]
        init='''#!/bin/sh
export PATH=/usr/bin
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
mount -t tmpfs tmpfs /run
mount -t tmpfs tmpfs /tmp
mkdir -p /run/udev /run/sdl
/usr/lib/systemd/systemd-udevd --daemon
for device in /sys/bus/pci/devices/*; do
    case "$(cat "$device/class")" in 0x03*) ;; *) continue;; esac
    vendor=$(cat "$device/vendor")
    case "$vendor" in
        0x8086) modprobe i915 || exit 1; export VK_DRIVER_FILES="INTEL_ICD"; break;;
        0x10de) modprobe nouveau atomic=1 || exit 1; export VK_DRIVER_FILES="NOUVEAU_ICD"; break;;
    esac
done
[ -n "$VK_DRIVER_FILES" ] || exit 1
modprobe snd_hda_intel
modprobe virtio_input
modprobe evdev
udevadm trigger --action=add
udevadm settle
export SDL_VIDEODRIVER=x11 SDL_AUDIODRIVER=alsa XDG_RUNTIME_DIR=/run/sdl
export SDL_AUDIO_ALSA_DEFAULT_PLAYBACK_DEVICE=plughw:0,3
for device in /sys/class/drm/card[0-9]*; do
    case "$device" in *-*) continue;; esac
    if [ "$(cat "$device/device/vendor" 2>/dev/null)" = "$vendor" ]; then
        export SDL_KMSDRM_DEVICE_INDEX="${device##*card}"
    fi
done
'''+f'export LD_LIBRARY_PATH={prefix}/lib\n'+'''
export DISPLAY=:0
cat > /etc/xorg.conf <<EOF
Section "Device"
    Identifier "Game GPU"
    Driver "modesetting"
    Option "kmsdev" "/dev/dri/card${SDL_KMSDRM_DEVICE_INDEX}"
    Option "AccelMethod" "glamor"
    Option "TearFree" "false"
EndSection
Section "ServerFlags"
    Option "AutoAddGPU" "false"
EndSection
EOF
/usr/lib/Xorg :0 -noreset -nolisten tcp -ac -config /etc/xorg.conf -logfile /var/log/Xorg.0.log &
xserver=$!
ready=0
for attempt in {1..100}; do
    if xdpyinfo >/dev/null 2>&1; then ready=1; break; fi
    if ! kill -0 "$xserver" 2>/dev/null; then break; fi
    sleep .1
done
if [ "$ready" != 1 ]; then
    cat /var/log/Xorg.0.log
    echo 'Linux vkQuake comparison: failed X11 startup'
    while :; do sleep 1; done
fi
xdpyinfo
# Use the first connector's EDID-preferred mode, matching the native game's
# first output. Xorg otherwise clones both monitors at their common mode.
xrandr > /run/outputs
primary=
while read -r connector status rest; do
    if [ "$status" = connected ]; then
        if [ -z "$primary" ]; then primary="$connector";
        else xrandr --output "$connector" --off || exit 1; fi
    fi
done < /run/outputs
[ -n "$primary" ] || exit 1
xrandr --output "$primary" --preferred --primary || exit 1
xrandr
echo 'Linux vkQuake comparison: beginning'
uname -a
cat /proc/meminfo
dmesg
for connector in /sys/class/drm/card*-*/status; do
    echo "DRM connector: $connector"
    cat "$connector"
done
mapfile -t benchmark_args < /etc/quake-benchmark.args || exit 1
# The benchmark and printk share ttyS0. Keep kernel records in the ring
# while the game emits timing rows, then retain them on the guest disk.
dmesg --console-off || exit 1
'''+"if [ \"$vendor\" = 0x10de ]; then\n echo '"+marker(compression)+"'\n export NVK_DEBUG='"+compression['nvk_debug']+"'\nfi\n"+'stdbuf -oL -eL '+str(build['executable'])+''' -basedir /opt/quake -userdir /var/lib/quake "${benchmark_args[@]}"
status=$?
dmesg > /var/log/quake-kernel.log
dmesg --console-on
sync
echo "Linux vkQuake comparison: exited status=$status"
while :; do sleep 1; done
'''
        init = init.replace('INTEL_ICD',str(icds['intel'])).replace('NOUVEAU_ICD',str(icds['nouveau']))
        (root/'init').write_text(init);(root/'init').chmod(0o755)
        disk=output/'root.raw'
        with os.fdopen(os.open(disk,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600),'wb') as stream:stream.truncate(1024**3)
        log=invocation/'linux-root.log'
        with log.open('w') as stream:
            subprocess.run(['mke2fs','-F','-t','ext4','-b4096','-I256','-E','lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0','-d',str(root),str(disk)],stdout=stream,stderr=subprocess.STDOUT,check=True)
            subprocess.run(['debugfs','-w',str(disk)],input='cd /dev\nmknod console c 5 1\nmknod null c 1 3\n',text=True,stdout=stream,stderr=subprocess.STDOUT,check=True)
            subprocess.run(['e2fsck','-fn',str(disk)],stdout=stream,stderr=subprocess.STDOUT,check=True)
    kernel=output/'vmlinuz';shutil.copyfile(modules/'vmlinuz',kernel)
    manifest=dict(**compression,benchmark_arguments_file='/etc/quake-benchmark.args',video_backend='x11',compositor=False,benchmark_patch_sha256=build.get("benchmark_patch_sha256"),kernel_release=kernel_release,inputs=inputs,build_sources=build['sources'],
                  kernel=str(kernel),kernel_sha256=digest(kernel),root=str(disk),root_sha256=digest(disk))
    path=output/'manifest.json';path.write_text(json.dumps(manifest,indent=2)+'\n')
    (work/'image.json').write_text(json.dumps(dict(manifest=str(path),sha256=digest(path)),indent=2)+'\n')
    print('Linux VM image: '+str(path),flush=True)
    return path

if __name__=='__main__':
    work=ROOT/'target/vkquake-linux'
    invocation=ROOT/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    invocation.mkdir(parents=True)
    print('Invocation: '+str(invocation),flush=True)
    prepare(work,invocation)
