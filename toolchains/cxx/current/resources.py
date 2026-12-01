#!/usr/bin/env python3
"""Build the native resource tar from authenticated current upstream inputs."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import tarfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
LIMIT = 8 * 1024 * 1024


def digest(data):
    return hashlib.sha256(data).hexdigest()


def checked(path, expected):
    data = path.read_bytes()
    if digest(data) != expected:
        raise ValueError('Resource input digest mismatch: ' + str(path))
    return data


def upstream(archive, expected):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(checked(archive, expected))) as source:
        for member in source:
            parts = PurePosixPath(member.name).parts
            if len(parts) < 2:
                continue
            relative = '/'.join(parts[1:])
            if relative.startswith('Base/res/'):
                name = 'res/' + relative[len('Base/res/'):]
            elif relative.startswith('WebCompat/') and relative.endswith('.json'):
                name = 'res/ladybird/site-compatibility/' + relative[len('WebCompat/'):]
            elif relative == 'LICENSE':
                name = 'licenses/ladybird.LICENSE'
            else:
                continue
            if member.isdir():
                continue
            if not member.isfile() or '..' in parts or name in files:
                raise ValueError('Invalid upstream resource: ' + member.name)
            files[name] = source.extractfile(member).read()
    if 'licenses/ladybird.LICENSE' not in files:
        raise ValueError('Missing upstream license')
    return files


def derpbird_resources(archive, expected):
    files = {}
    prefixes = {
        'native/Resources/': 'res/ladybird/derpbird/',
        'third_party/ublock-resources/': 'res/ladybird/ublock-resources/',
    }
    with tarfile.open(fileobj=io.BytesIO(checked(archive, expected))) as source:
        for member in source:
            parts = PurePosixPath(member.name).parts
            relative = '/'.join(parts[1:])
            if member.isdir():
                continue
            for prefix, destination in prefixes.items():
                if relative.startswith(prefix):
                    name = destination + relative[len(prefix):]
                    if not member.isfile() or '..' in parts or name in files:
                        raise ValueError('Invalid DerpBird resource: ' + member.name)
                    files[name] = source.extractfile(member).read()
    files['res/ladybird/templates/derpbird-click-to-load.html'] = files[
        'res/ladybird/derpbird/DerpBirdClickToLoad.html']
    return files


def write_bundle(files, output):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode='w', format=tarfile.USTAR_FORMAT) as archive:
        for name, data in sorted(files.items()):
            if name.startswith('/') or '..' in PurePosixPath(name).parts:
                raise ValueError('Invalid resource destination')
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o644
            archive.addfile(info, io.BytesIO(data))
    data = stream.getvalue()
    if len(data) > LIMIT:
        raise ValueError('Resource tar exceeds kernel 8 MiB bound')
    output.mkdir(parents=True, exist_ok=False)
    (output/'resources.tar').write_bytes(data)
    manifest = dict(schema=1, sha256=digest(data), bytes=len(data), files=[
        dict(destination='/'+name, bytes=len(value), sha256=digest(value))
        for name, value in sorted(files.items())])
    (output/'resources.json').write_text(json.dumps(manifest, indent=2)+'\n')
    return manifest


def liberation_fonts(archive, expected):
    names={f'Liberation{family}-{style}.ttf'
           for family in ('Mono','Sans','Serif')
           for style in ('Regular','Bold','Italic','BoldItalic')}
    names.add('LICENSE')
    files={}
    with tarfile.open(fileobj=io.BytesIO(checked(archive,expected))) as source:
        for member in source:
            parts=PurePosixPath(member.name).parts
            if len(parts)!=2 or parts[1] not in names:
                continue
            name=parts[1]
            destination='licenses/Liberation.OFL.txt' if name=='LICENSE' else 'res/fonts/'+name
            if not member.isfile() or destination in files:
                raise ValueError('Invalid Liberation font resource')
            files[destination]=source.extractfile(member).read()
    if len(files)!=len(names):
        raise ValueError('Incomplete Liberation font archive')
    return files


def build(work, output):
    expected, filename, _ = (HERE/'source.lock').read_text().split()
    files = upstream(work/filename, expected)
    for line in (HERE/'dependencies.lock').read_text().splitlines():
        if line and not line.startswith('#'):
            expected, filename, _ = line.split()
            if filename == 'derpbird.tar.gz':
                files.update(derpbird_resources(work/filename, expected))
                break
    else:
        raise ValueError('Missing DerpBird source pin')
    files['res/fonts.conf'] = (HERE/'fonts.conf').read_bytes()
    for line in (HERE/'data.lock').read_text().splitlines():
        expected, filename, _ = line.split()
        if filename == 'font-licenses/OFL.txt':
            files['licenses/NotoEmoji.OFL.txt'] = checked(work/filename, expected)
        elif filename == 'liberation-fonts.tar.gz':
            files.update(liberation_fonts(work/filename,expected))
    if 'licenses/NotoEmoji.OFL.txt' not in files:
        raise ValueError('Missing Noto Emoji license')
    return write_bundle(files, output)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(build(args.work, args.output)))
