# SPDX-License-Identifier: MIT
"""Linux comparison inside the shared Mind VFIO reservation and launch contract."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream,'sha256').hexdigest()


def install_benchmark_arguments(image, directory, vsync, gpu_timing, run, *, intel=False):
    from timing import benchmark_arguments
    arguments = benchmark_arguments(vsync, gpu_timing, intel=intel)
    argument_file = directory/'benchmark-arguments.txt'
    argument_file.write_text('\n'.join(arguments)+'\n')
    run('debugfs','-w','-R','write '+str(argument_file)+' /etc/quake-benchmark.args',str(image),capture_output=True)
    installed = run('debugfs','-R','cat /etc/quake-benchmark.args',str(image),capture_output=True)
    if installed.stdout != argument_file.read_bytes():
        raise ValueError('Linux runtime arguments were not installed')
    return arguments


def traced_init(text):
    command="stdbuf -oL -eL "
    if text.count(command)!=1:raise ValueError('Linux game launch is not unique')
    return text.replace(command,"/usr/bin/strace -f -ttt -T -yy -e trace=%file,read,pread64,lseek,close -e raw=read,pread64 -o /var/log/quake-file.trace "+command)


def install_file_trace(image,directory,run):
    executable=Path('/usr/bin/strace')
    linked=subprocess.run(['ldd',str(executable)],text=True,capture_output=True,check=True)
    if 'not found' in linked.stdout:raise ValueError('strace dependency missing')
    inputs={executable}
    for line in linked.stdout.splitlines():
        match=re.search(r'(?:=>\s+)?(/\S+)\s+\(',line)
        if match:inputs.add(Path(match[1]))
    for source in sorted(inputs):
        stat=run('debugfs','-R','stat '+str(source),str(image),capture_output=True)
        if b'Inode:' in stat.stdout:continue
        run('debugfs','-w','-R','write '+str(source)+' '+str(source),str(image),capture_output=True)
        run('debugfs','-w','-R','set_inode_field '+str(source)+' mode 0100755',str(image),capture_output=True)
    original=run('debugfs','-R','cat /init',str(image),capture_output=True).stdout.decode()
    path=directory/'traced-init';path.write_text(traced_init(original))
    run('debugfs','-w','-R','rm /init',str(image),capture_output=True)
    run('debugfs','-w','-R','write '+str(path)+' /init',str(image),capture_output=True)
    run('debugfs','-w','-R','set_inode_field /init mode 0100755',str(image),capture_output=True)


def timedemo(serial):
    rows=re.findall(r'^\s*(\d+) frames\s+([0-9]+(?:\.[0-9]+)?) seconds\s+([0-9]+(?:\.[0-9]+)?) fps\s*$',serial,re.M)
    if not rows:return None
    frames,seconds,fps=map(float,rows[-1])
    if frames<2 or seconds<=0 or fps<=0 or not ((seconds-.05)*(fps-.05) <= frames <= (seconds+.05)*(fps+.05)):
        raise ValueError('invalid timedemo measurement')
    return dict(frames=int(frames),seconds=seconds,fps=fps)


def run(vfio,selector,esp,directory,seconds,pinning,vsync,gpu_timing,intel_gpu_fixture):
    intel = intel_gpu_fixture.enabled()
    directory.mkdir()
    outcome=dict(success=False,kind='vkquake-linux-timedemo',physical_image_verified=False,physical_audio_verified=False)
    proc=qmp=None
    file_trace=os.environ.get('ALUMINOS_VKQUAKE_FILE_TRACE','0')=='1'
    outcome['file_trace']=file_trace
    outcome['performance_comparable']=not file_trace
    socket=Path(f'/run/aluminos-vfio-{os.getpid()}.sock')
    try:
        root=Path(vfio.__file__).resolve().parents[1]
        selected=json.loads(selector.read_text())
        manifest=Path(selected['manifest'])
        if not manifest.is_file() or digest(manifest)!=selected['sha256']:raise ValueError('Linux image manifest changed')
        image=json.loads(manifest.read_text())
        from nvk_compression import authenticated_configuration,require_compression
        if not intel:
            outcome.update(authenticated_configuration(image))
        for key in ('kernel','root'):
            path=Path(image[key])
            if not path.is_file() or path.is_symlink() or ',' in str(path) or digest(path)!=image[key+'_sha256']:
                raise ValueError('Linux '+key+' changed or is not a regular owned file')
        (directory/'image-manifest.json').write_text(json.dumps(image,indent=2))
        vfio.validate_native_esp(esp,root,browser=True)
        pins=dict(line.split('=',1) for line in (esp/'launch-contract').read_text().splitlines() if '=' in line)
        vfio.run('python3',str(root/'toolchains/qemu/slirp/rom-snapshot.py'),str(vfio.BROWSER_ROMS),str(directory/'roms'),str(directory/'roms.json'))
        if digest(directory/'roms.json')!=pins['qemu-rom-manifest-sha256']:raise ValueError('QEMU ROM snapshot changed')
        (directory/'lib').mkdir()
        shutil.copyfile(vfio.BROWSER_SLIRP,directory/'lib/libslirp.so.0')
        if digest(directory/'lib/libslirp.so.0')!=pins['libslirp-sha256']:raise ValueError('QEMU slirp snapshot changed')
        writable=directory/'linux-root.raw'
        subprocess.run(['cp','--reflink=auto','--sparse=always','--',image['root'],str(writable)],check=True)
        writable.chmod(0o644)
        if image.get('benchmark_arguments_file') != '/etc/quake-benchmark.args':
            raise ValueError('Linux root must be rebuilt for shared runtime benchmark arguments')
        outcome['benchmark_arguments'] = install_benchmark_arguments(writable,directory,vsync,gpu_timing,vfio.run,intel=intel)
        outcome['retained_root']=str(writable)
        if file_trace:install_file_trace(writable,directory,vfio.run)
        args=vfio.browser_arguments(vfio.base_arguments(directory,socket),relative_pointer=True)
        # Same machine, CPU features, RAM, input, PCI placement and device pair.
        # Only the guest boot protocol differs: the Linux kernel boots directly.
        for i in range(len(args)-2,0,-1):
            if args[i]=='-drive' and args[i+1].startswith('if=pflash,'):del args[i:i+2]
        args=vfio.uart_arguments(args,directory)
        args+=['-L',str(directory/'roms'),'-kernel',image['kernel'],'-append',
               'root=/dev/vda rootwait rw init=/init console=ttyS0,115200 panic=-1']
        args += vfio.root_disk_arguments(writable)
        args += vfio.qemu_block_trace_arguments(directory,enabled=gpu_timing or file_trace)
        args = vfio.qemu_launch_command(args,benchmark=True)
        (directory/'command.json').write_text(json.dumps(args,indent=2))
        environment=dict(os.environ)
        for key in ('LD_PRELOAD','LD_AUDIT','LD_LIBRARY_PATH'):environment.pop(key,None)
        environment['LD_LIBRARY_PATH']=str(directory/'lib')
        with (directory/'qemu.stderr.log').open('w') as stderr,(directory/'qmp.jsonl').open('w') as log:
            proc=subprocess.Popen(args,stdout=stderr,stderr=stderr,env=environment)
            intel_gpu_fixture.started(proc)
            deadline=time.monotonic()+15
            while not socket.exists():
                if proc.poll() is not None or time.monotonic()>deadline:raise RuntimeError('Linux QEMU did not open QMP')
                time.sleep(.05)
            qmp=vfio.QMP(socket,log)
            vfio.admit_owned_qemu(proc,qmp,pinning,directory,benchmark=True)
            qmp.call('cont')
            deadline=time.monotonic()+seconds
            quit_sent=False
            while time.monotonic()<deadline:
                if proc.poll() is not None:raise RuntimeError('Linux VM exited before benchmark completion')
                serial=(directory/'serial.log').read_text(errors='replace')
                measurement=timedemo(serial)
                if measurement and 'timedemo-timing-end' in serial and not quit_sent:
                    vfio.verify_scheduler(proc.pid,directory/'host-scheduling.json')
                    from timing import parse
                    (directory/'frame-timings.json').write_text(json.dumps(parse(serial),indent=2))
                    from input_check import exercise
                    exercise(qmp,lambda:(directory/'serial.log').read_text(errors='replace'),directory)
                    for key in ('q','u','i','t','ret'):
                        for down in (True,False):
                            qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}]})
                        time.sleep(.15)
                    quit_sent=True
                exit_match=re.search(r'^Linux vkQuake comparison: exited status=(\d+)$',serial,re.M)
                if exit_match:
                    if not measurement or exit_match[1]!='0' or 'Task workers joined' not in serial:raise RuntimeError('Linux vkQuake failed; see serial.log')
                    if intel:
                        device = re.search(r'^Device: (Intel[^\r\n]*)', serial, re.M|re.I)
                        if not device: raise RuntimeError('vkQuake did not report the Intel Vulkan device')
                        outcome['vulkan_device'] = device[1]
                    else:
                        outcome.update(require_compression(image,serial))
                    from timing import parse, require_gpu
                    timings=parse(serial)
                    if timings is None:raise RuntimeError('missing frame timing report')
                    from timing import present_mode
                    outcome['present_mode']=present_mode(serial,vsync)
                    (directory/'frame-timings.json').write_text(json.dumps(timings,indent=2))
                    gpu=require_gpu(serial,gpu_timing)
                    if gpu is not None:
                        (directory/'gpu-timings.json').write_text(json.dumps(gpu,indent=2))
                        outcome['gpu_timing_verified']=True
                    outcome.update(success=True,timedemo=measurement,frame_timing_verified=True,application_exit=0,gameplay_input_verified=True)
                    qmp.call('quit');proc.wait(timeout=10)
                    if proc.returncode:raise RuntimeError('Linux QEMU shutdown failed')
                    if file_trace:
                        vfio.run('debugfs','-R','dump /var/log/quake-file.trace '+str(directory/'quake-file.trace'),str(writable),capture_output=True)
                        if not (directory/'quake-file.trace').is_file():raise ValueError('missing Linux syscall trace')
                    from screenshot import extract
                    extract(writable,'/var/lib/quake/id1',directory)
                    return
                time.sleep(.1)
            raise RuntimeError('Linux vkQuake timed out; see serial.log')
    except Exception as error:
        outcome['success']=False;outcome['error']=str(error)
        raise
    finally:
        if qmp:qmp.close()
        if proc and proc.poll() is None:
            proc.terminate()
            try:proc.wait(timeout=10)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
        if proc: intel_gpu_fixture.reaped(proc)
        socket.unlink(missing_ok=True)
        (directory/'outcome.json').write_text(json.dumps(outcome,indent=2))
        (directory/'diagnostic-acceptance.txt').write_text('Linux vkQuake timedemo and application exit only. Physical image/audio, matching render settings and comparative conclusions require separate evidence.\n')
