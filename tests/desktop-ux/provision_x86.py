#!/usr/bin/env python3
"""Freeze the accepted desktop QEMU's ELF closure without executing it.

The output is an isolated, read-only bundle. It does not install anything or
modify the host loader, libraries, firmware or QEMU. Run verification on the
remote test host before executing the bundled loader.
"""
import argparse
import hashlib
import json
import re
import shutil
import subprocess
from pathlib import Path


def sha(path):
    value = hashlib.sha256()
    with Path(path).open('rb') as source:
        for block in iter(lambda: source.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def pins(root):
    return dict(line.split('=', 1) for line in (root / 'xtask/dependencies.txt').read_text().splitlines()
                if line and not line.startswith('#') and '=' in line)


def record(path, value):
    path.write_text(json.dumps(value, sort_keys=True, indent=2) + '\n')


def verify(bundle):
    bundle = Path(bundle).resolve()
    manifest = json.loads((bundle / 'manifest.json').read_text())
    actual = set()
    for path in bundle.rglob('*'):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError(f'non-regular bundle entry: {path}')
        if path.is_file() and path != bundle / 'manifest.json':
            relative = path.relative_to(bundle).as_posix()
            if relative not in manifest['files']:
                raise ValueError(f'unmanifested bundle entry: {relative}')
            row = manifest['files'][relative]
            if path.stat().st_size != row['size'] or sha(path) != row['sha256']:
                raise ValueError(f'bundle bytes differ: {relative}')
            actual.add(relative)
    if actual != set(manifest['files']):
        raise ValueError('bundle files missing')
    return manifest


def freeze(root, destination):
    root, destination = Path(root).resolve(), Path(destination).resolve()
    expected = pins(root)
    qemu = root / 'target/x86-desktop-input-build/build/qemu-system-x86_64'
    if sha(qemu) != expected['qemu_x86_desktop_input_binary']:
        raise ValueError('accepted input-fixed QEMU hash mismatch')
    destination.mkdir(parents=True, exist_ok=False)
    files, graph = {}, {}

    def copy(source, name):
        target = destination / name
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.exists():
            if sha(source) != sha(target):
                raise ValueError(f'ELF basename collision: {name}')
            return
        shutil.copyfile(source, target)
        target.chmod(0o555 if name.startswith(('bin/', 'lib/')) else 0o444)
        files[name] = {'source': str(source), 'size': target.stat().st_size, 'sha256': sha(target)}

    cache = {}
    for line in subprocess.check_output(['ldconfig', '-p'], text=True).splitlines():
        match = re.match(r'\s*(\S+) \(([^)]+)\) => (.+)', line)
        if match and 'x86-64' in match[2]:
            cache.setdefault(match[1], Path(match[3]))
    interpreter = re.search(r'Requesting program interpreter: ([^\]]+)',
                            subprocess.check_output(['readelf', '-l', str(qemu)], text=True))[1]
    copy(Path(interpreter).resolve(), 'lib/' + Path(interpreter).name)
    copy(qemu, 'bin/qemu-system-x86_64')
    pending, seen = [qemu], set()
    while pending:
        source = pending.pop().resolve()
        if source in seen:
            continue
        seen.add(source)
        dynamic = subprocess.check_output(['readelf', '-d', str(source)], text=True)
        needed = re.findall(r'\(NEEDED\).*\[([^\]]+)\]', dynamic)
        directories = [source.parent]
        for search in re.findall(r'\((?:RPATH|RUNPATH)\).*\[([^\]]+)\]', dynamic):
            directories += [Path(part.replace('${ORIGIN}', str(source.parent)).replace('$ORIGIN', str(source.parent)))
                            for part in search.split(':') if part]
        dependencies = {}
        for name in needed:
            candidates = [directory / name for directory in directories] + [cache.get(name, Path('/nonexistent'))]
            path = next((p.resolve() for p in candidates if p.is_file()), None)
            if path is None:
                raise ValueError(f'unresolved dependency {source}: {name}')
            if 'Advanced Micro Devices X86-64' not in subprocess.check_output(['readelf', '-h', str(path)], text=True):
                raise ValueError(f'non-x86_64 dependency: {path}')
            copy(path, 'lib/' + name)
            dependencies[name] = str(path)
            pending.append(path)
        graph[str(source)] = dependencies
    for name in ('libnss_dns.so.2', 'libnss_files.so.2'):
        if name in cache:
            copy(cache[name].resolve(), 'lib/' + name)
    if files['lib/libslirp.so.0']['sha256'] != expected['libslirp_x86_desktop_audio_shared']:
        raise ValueError('accepted libslirp hash mismatch')
    firmware = root / 'toolchains/firmware/evidence/artifacts'
    for source_name, target, pin in (
        ('OVMF_CODE_4M.no-net.fd', 'CODE.fd', 'OVMF_CODE_4M.no-net.fd'),
        ('OVMF_VARS_4M.no-net.fd', 'VARS.fd', 'OVMF_VARS_4M.fd'),
    ):
        source = firmware / source_name
        if sha(source) != expected[pin]:
            raise ValueError(f'firmware hash mismatch: {source}')
        copy(source, 'firmware/' + target)
    rom_manifest = root / 'target/local-current-desktop/qemu-roms.json'
    if sha(rom_manifest) != expected['qemu_deadline_rom_manifest']:
        raise ValueError('accepted ROM manifest hash mismatch')
    roms = root / 'target/local-current-desktop/qemu-roms'
    for name, digest in json.loads(rom_manifest.read_text())['files'].items():
        relative = Path(name)
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('invalid ROM manifest path')
        source = roms / relative
        if source.is_symlink() or sha(source) != digest:
            raise ValueError(f'ROM hash mismatch: {source}')
        copy(source, 'roms/' + name)
    copy(rom_manifest, 'roms-manifest.json')
    for name in ('kernel/src/main.rs', 'scripts/run-local-desktop.py', 'board/qemu-q35/spcr.py',
                 'tests/desktop-ux/provision_x86.py'):
        copy(root / name, 'provenance/' + name)
    config = root / 'target/x86-desktop-input-build/build/config-host.h'
    if '#undef CONFIG_MODULES' not in config.read_text():
        raise ValueError('portable bundle assumes accepted QEMU has no loadable QEMU modules')
    copy(config, 'provenance/qemu-config-host.h')
    result = {'schema': 1, 'qemu_sha256': expected['qemu_x86_desktop_input_binary'],
              'interpreter': 'lib/' + Path(interpreter).name, 'files': files, 'elf_dependencies': graph,
              'qemu_modules': False, 'origin': str(root),
              'execution': 'private loader --inhibit-cache --library-path BUNDLE/lib BUNDLE/bin/qemu-system-x86_64'}
    record(destination / 'manifest.json', result)
    (destination / 'manifest.json').chmod(0o444)
    verify(destination)
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument('--verify', type=Path)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    if args.verify:
        result = verify(args.verify)
    else:
        if args.output is None:
            parser.error('--output is required when freezing')
        result = freeze(args.root, args.output)
    print(json.dumps({'qemu_sha256': result['qemu_sha256'], 'file_count': len(result['files'])}))
